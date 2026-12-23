//! A Phyrexian Metamorph that isn't cast and copies Mox Diamond (#1636). First everybody chooses,
//! then it is decided where each card goes. Only then is the land discarded, and only for a card
//! that enters (CR 614.6, 614.12).

use super::*;
use mtg_kernel::eternal_e9b_v1::has_void_counter;

const METAMORPH: &str = "Phyrexian Metamorph";
const MOX: &str = "Mox Diamond";
const PRIEST: &str = "Containment Priest";
/// Another creature with the mana value of Metamorph, for Stronghold Gambit.
const BALOTH: &str = "Ravenous Baloth";

/// Who acts, and who gets the Metamorph.
const SEATS: [(PlayerId, PlayerId); 4] = [(P0, P0), (P0, P1), (P1, P0), (P1, P1)];

/// Plays on in the game and in a saved and loaded copy of it. Both must stay equal.
fn both(state: &mut GameState, play: impl Fn(&mut GameState)) {
    let mut loaded = roundtrip_snapshot(state);
    play(&mut loaded);
    play(state);
    assert_eq!(
        engine::advance_until_decision(&mut loaded),
        engine::advance_until_decision(state)
    );
    assert_eq!(loaded.state_hash(), state.state_hash());
}

/// The game goes on to a question for `player`, who answers it.
fn answer(state: &mut GameState, player: PlayerId, action: Action) {
    let asked = match settle(state) {
        Some(
            Decision::ChooseEffectTargets { player, .. }
            | Decision::ChooseEffectOption { player, .. },
        ) => player,
        other => panic!("expected a question, got {other:?}"),
    };
    assert_eq!(asked, player);
    both(state, |state| act(state, action.clone()));
}

fn choose(state: &mut GameState, player: PlayerId, card: ObjectId) {
    answer(
        state,
        player,
        Action::ChooseEffectTarget(Target::Object(card)),
    );
}

/// The active player chooses first. `owner` chooses `own`, the other player `other`.
fn choose_cards(state: &mut GameState, owner: PlayerId, own: ObjectId, other: ObjectId) {
    for player in [state.active_player, state.active_player.opponent()] {
        choose(state, player, if player == owner { own } else { other });
    }
}

/// `player` controls Mox Diamond and Absorbing Man, who became a copy of it in their last main
/// phase. He is still a creature then. Returns both when `active` has a main phase.
fn mox_and_absorbing_man(
    state: &mut GameState,
    player: PlayerId,
    active: PlayerId,
) -> [ObjectId; 2] {
    let mox = put(state, player, MOX, Zone::Battlefield);
    let man = put(state, player, "Absorbing Man", Zone::Battlefield);
    run_until(
        state,
        |state| state.objects.get(man).card_def == id(MOX) && state.stack.is_empty(),
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(mox)) =>
            {
                Some(Action::ChooseTarget(Target::Object(mox)))
            }
            _ => None,
        },
    );
    pass_until(state, |state| {
        state.active_player == active && state.step == Step::Main1 && state.stack.is_empty()
    });
    assert_eq!(state.objects.get(man).card_def, id(MOX));
    assert!(engine::object_has_type(state, man, CardType::Creature));
    [mox, man]
}

/// How many lands were discarded for a copy of Mox Diamond, from the record of the game.
fn payments(state: &GameState) -> usize {
    state
        .engine
        .event_history
        .iter()
        .filter(|event| {
            serde_json::to_value(event).unwrap()["CopyEntryProvenanceV1"]["journal"]
                .get("CopyDiscardPaid")
                .is_some()
        })
        .count()
}

/// The Metamorph copies Absorbing Man as Mox Diamond, or Mox Diamond itself, and its owner names a
/// land. Containment Priest exiles only the creature, and then the land stays in hand. `route`
/// starts the spell or ability and returns the Metamorph.
fn check(
    seats: &[(PlayerId, PlayerId)],
    route: impl Fn(&mut GameState, PlayerId, PlayerId) -> ObjectId,
) {
    for &(caster, owner) in seats {
        for creature in [true, false] {
            for priest in [true, false] {
                let mut state = game(&["Lightning Bolt"; 20]);
                let [mox, man] = mox_and_absorbing_man(&mut state, owner.opponent(), caster);
                if priest {
                    put(&mut state, caster, PRIEST, Zone::Battlefield);
                }
                let land = put(&mut state, owner, "Taiga", Zone::Hand);
                let metamorph = route(&mut state, caster, owner);
                choose(&mut state, owner, if creature { man } else { mox });
                assert_eq!(zone(&state, land), Zone::Hand);
                answer(&mut state, owner, Action::ChooseEffectOption(1));
                both(&mut state, settled);

                let enters = !(creature && priest);
                let (name, to, land_to) = if enters {
                    (MOX, Zone::Battlefield, Zone::Graveyard)
                } else {
                    (METAMORPH, Zone::Exile, Zone::Hand)
                };
                let case = format!(
                    "{caster:?} acts, the Metamorph of {owner:?}, a creature: {creature}, the \
                     Priest: {priest}"
                );
                assert_eq!(zone(&state, metamorph), to, "{case}");
                assert_eq!(state.objects.get(metamorph).card_def, id(name), "{case}");
                assert_eq!(zone(&state, land), land_to, "{case}");
                assert_eq!(payments(&state), usize::from(enters), "{case}");
                both(&mut state, |state| {
                    pass_until(state, |state| {
                        state.active_player != caster && state.step == Step::Main1
                    })
                });
            }
        }
    }
}

#[test]
fn reanimate_pays_for_a_mox_diamond_copy_only_if_it_enters() {
    check(&[(P0, P0), (P1, P1)], |state, caster, _| {
        let metamorph = put(state, caster, METAMORPH, Zone::Graveyard);
        let spell = put(state, caster, "Reanimate", Zone::Hand);
        pool(state, caster, &[ManaColor::B], 0);
        cast(state, spell, &[Target::Object(metamorph)]);
        metamorph
    });
}

#[test]
fn exhume_pays_for_a_mox_diamond_copy_only_if_it_enters() {
    check(&SEATS, |state, caster, owner| {
        let metamorph = put(state, owner, METAMORPH, Zone::Graveyard);
        put(state, owner.opponent(), BALOTH, Zone::Graveyard);
        let spell = put(state, caster, "Exhume", Zone::Hand);
        pool(state, caster, &[ManaColor::B], 1);
        cast(state, spell, &[]);
        metamorph
    });
}

/// Exhume returns the Priest beside the creature copy. A Priest that enters at the same time
/// doesn't exile it (#1718), so its owner discards the land.
#[test]
fn exhume_pays_for_a_mox_diamond_copy_beside_an_entering_containment_priest() {
    for (caster, owner) in SEATS {
        let mut state = game(&["Lightning Bolt"; 20]);
        let [_, man] = mox_and_absorbing_man(&mut state, owner.opponent(), caster);
        let metamorph = put(&mut state, owner, METAMORPH, Zone::Graveyard);
        let priest = put(&mut state, owner.opponent(), PRIEST, Zone::Graveyard);
        let land = put(&mut state, owner, "Taiga", Zone::Hand);
        let spell = put(&mut state, caster, "Exhume", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::B], 1);
        cast(&mut state, spell, &[]);
        choose(&mut state, owner, man);
        answer(&mut state, owner, Action::ChooseEffectOption(1));
        both(&mut state, settled);
        assert_eq!(
            [metamorph, priest, land].map(|card| zone(&state, card)),
            [Zone::Battlefield, Zone::Battlefield, Zone::Graveyard],
            "Exhume by {caster:?}, the Metamorph of {owner:?}"
        );
        assert_eq!(state.objects.get(metamorph).card_def, id(MOX));
        assert_eq!(payments(&state), 1);
        both(&mut state, |state| act(state, Action::Pass));
    }
}

#[test]
fn stronghold_gambit_pays_for_a_mox_diamond_copy_only_if_it_enters() {
    check(&SEATS, |state, caster, owner| {
        let metamorph = put(state, owner, METAMORPH, Zone::Hand);
        let baloth = put(state, owner.opponent(), BALOTH, Zone::Hand);
        let spell = put(state, caster, "Stronghold Gambit", Zone::Hand);
        pool(state, caster, &[ManaColor::R], 1);
        cast(state, spell, &[]);
        choose_cards(state, owner, metamorph, baloth);
        metamorph
    });
}

#[test]
fn goblin_welder_pays_for_a_mox_diamond_copy_only_if_it_enters() {
    check(&SEATS, |state, caster, owner| {
        let welder = put(state, caster, "Goblin Welder", Zone::Battlefield);
        let stone = put(state, owner, "Mind Stone", Zone::Battlefield);
        let metamorph = put(state, owner, METAMORPH, Zone::Graveyard);
        let targets = [stone, metamorph].map(Target::Object);
        activate(state, welder, 0, &targets);
        metamorph
    });
}

/// Goblin Welder sacrifices the Priest itself, which is an artifact this turn. It was on the
/// battlefield until then, so it still exiles the creature (CR 614.4), and nobody discards a land.
#[test]
fn goblin_welder_keeps_the_land_when_the_sacrificed_priest_exiles_a_mox_diamond_copy() {
    for (player, owner) in SEATS {
        let mut state = game(&["Lightning Bolt"; 20]);
        let [_, man] = mox_and_absorbing_man(&mut state, owner.opponent(), player);
        let welder = put(&mut state, player, "Goblin Welder", Zone::Battlefield);
        let coating = put(&mut state, player, "Liquimetal Coating", Zone::Battlefield);
        let priest = put(&mut state, owner, PRIEST, Zone::Battlefield);
        let metamorph = put(&mut state, owner, METAMORPH, Zone::Graveyard);
        let land = put(&mut state, owner, "Taiga", Zone::Hand);
        activate(&mut state, coating, 0, &[Target::Object(priest)]);
        settled(&mut state);
        let targets = [priest, metamorph].map(Target::Object);
        activate(&mut state, welder, 0, &targets);
        choose(&mut state, owner, man);
        answer(&mut state, owner, Action::ChooseEffectOption(1));
        both(&mut state, settled);
        assert_eq!(
            [priest, metamorph, land].map(|card| zone(&state, card)),
            [Zone::Graveyard, Zone::Exile, Zone::Hand],
            "the Welder of {player:?}, the Priest of {owner:?}"
        );
        assert_eq!(payments(&state), 0);
    }
}

/// Goblin Welder sacrifices a red artifact, which Dauthi Voidwalker and Sanctifier en-Vec both
/// exile. Its controller chooses how (CR 616.1). The land for the returning copy of Mox Diamond is
/// already discarded then. A game saved at that question goes on.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn popular_goblin_welder_asks_how_the_artifact_is_exiled_after_a_mox_diamond_copy_paid() {
    for (player, owner) in SEATS {
        for void in [false, true] {
            let mut state = game(&["Lightning Bolt"; 20]);
            state.active_player = player;
            state.priority_player = player;
            let mox = put(&mut state, owner.opponent(), MOX, Zone::Battlefield);
            for name in ["Dauthi Voidwalker", "Sanctifier en-Vec"] {
                put(&mut state, owner.opponent(), name, Zone::Battlefield);
            }
            let welder = put(&mut state, player, "Goblin Welder", Zone::Battlefield);
            let red = put(
                &mut state,
                owner,
                "Clockwork Percussionist",
                Zone::Battlefield,
            );
            let metamorph = put(&mut state, owner, METAMORPH, Zone::Graveyard);
            put(&mut state, owner, "Taiga", Zone::Hand);
            let targets = [red, metamorph].map(Target::Object);
            activate(&mut state, welder, 0, &targets);
            choose(&mut state, owner, mox);
            answer(&mut state, owner, Action::ChooseEffectOption(1));
            assert_eq!(payments(&state), 1);
            assert_eq!(
                [red, metamorph].map(|card| zone(&state, card)),
                [Zone::Battlefield, Zone::Graveyard]
            );
            answer(
                &mut state,
                owner,
                Action::ChooseEffectOption(u16::from(void)),
            );
            both(&mut state, settled);
            assert_eq!(
                [red, metamorph].map(|card| zone(&state, card)),
                [Zone::Exile, Zone::Battlefield],
                "the Welder of {player:?}, the artifacts of {owner:?}"
            );
            assert_eq!(has_void_counter(&state, red), void);
            assert_eq!(state.objects.get(metamorph).card_def, id(MOX));
        }
    }
}

/// Aether Vial puts the Metamorph in by itself, with the same questions.
#[test]
fn aether_vial_pays_for_a_mox_diamond_copy_only_if_it_enters() {
    for player in [P0, P1] {
        for creature in [true, false] {
            for priest in [true, false] {
                let mut state = vial_metamorph_opening(player, METAMORPH);
                for opening in [
                    Action::ChooseLondonMulligan { mulligan: false },
                    Action::FinishEffectSelection,
                ] {
                    for _ in [P0, P1] {
                        act(&mut state, opening.clone());
                    }
                }
                let in_hand = |state: &GameState, name: &str| {
                    let hand = state.players[player.index()].hand.iter().copied();
                    hand.filter(|&card| state.objects.get(card).card_def == id(name))
                        .collect::<Vec<_>>()
                };
                pass_until(&mut state, |state| state.step == Step::Main1);
                let vial = in_hand(&state, "Aether Vial")[0];
                pool(&mut state, player, &[], 1);
                cast(&mut state, vial, &[]);
                settled(&mut state);
                state.objects.get_mut(vial).counters.charge = 4;
                let [mox, man] = mox_and_absorbing_man(&mut state, player.opponent(), player);
                if priest {
                    put(&mut state, player, PRIEST, Zone::Battlefield);
                }

                let metamorph = in_hand(&state, METAMORPH)[0];
                let lands = in_hand(&state, "Island").len();
                activate(&mut state, vial, 0, &[]);
                choose(&mut state, player, metamorph);
                choose(&mut state, player, if creature { man } else { mox });
                answer(&mut state, player, Action::ChooseEffectOption(1));
                both(&mut state, settled);

                let enters = !(creature && priest);
                let (name, to) = if enters {
                    (MOX, Zone::Battlefield)
                } else {
                    (METAMORPH, Zone::Exile)
                };
                let case = format!("{player:?}, a creature: {creature}, the Priest: {priest}");
                assert_eq!(zone(&state, metamorph), to, "{case}");
                assert_eq!(state.objects.get(metamorph).card_def, id(name), "{case}");
                assert_eq!(
                    in_hand(&state, "Island").len(),
                    lands - usize::from(enters),
                    "{case}"
                );
                assert_eq!(payments(&state), usize::from(enters), "{case}");
                both(&mut state, |state| {
                    pass_until(state, |state| {
                        state.active_player != player && state.step == Step::Main1
                    })
                });
            }
        }
    }
}

/// Without a discard, the copy of Mox Diamond goes to the graveyard. A Dauthi Voidwalker or
/// Leyline of the Void that enters at the same time doesn't replace that (CR 614.4). One that was
/// there before does.
#[test]
fn show_and_tell_puts_an_exiling_card_beside_a_mox_diamond_copy_without_a_discard() {
    for (caster, owner) in SEATS {
        for (exiler, there_before) in [
            ("Dauthi Voidwalker", false),
            ("Dauthi Voidwalker", true),
            ("Leyline of the Void", false),
            ("Leyline of the Void", true),
        ] {
            let other = owner.opponent();
            let mut state = islands();
            state.active_player = caster;
            state.priority_player = caster;
            let mox = put(&mut state, owner, MOX, Zone::Battlefield);
            let entering = if there_before {
                put(&mut state, other, exiler, Zone::Battlefield);
                BALOTH
            } else {
                exiler
            };
            let entering = put(&mut state, other, entering, Zone::Hand);
            let metamorph = put(&mut state, owner, METAMORPH, Zone::Hand);
            let land = put(&mut state, owner, "Taiga", Zone::Hand);
            let spell = put(&mut state, caster, "Show and Tell", Zone::Hand);
            pool(&mut state, caster, &[ManaColor::U], 2);
            cast(&mut state, spell, &[]);
            choose_cards(&mut state, owner, metamorph, entering);
            choose(&mut state, owner, mox);
            answer(&mut state, owner, Action::ChooseEffectOption(0));
            both(&mut state, settled);
            let to = if there_before {
                Zone::Exile
            } else {
                Zone::Graveyard
            };
            assert_eq!(
                [metamorph, entering, land].map(|card| zone(&state, card)),
                [to, Zone::Battlefield, Zone::Hand],
                "Show and Tell by {caster:?}, the Metamorph of {owner:?}, {exiler} there before: \
                 {there_before}"
            );
            assert_eq!(
                has_void_counter(&state, metamorph),
                there_before && exiler == "Dauthi Voidwalker"
            );
            both(&mut state, |state| act(state, Action::Pass));
        }
    }
}
