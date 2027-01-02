//! Mox Diamond is put into its owner's graveyard instead of entering if its controller doesn't
//! discard a land card (#1764). Then nothing sees it enter or leave (CR 614.6), and a permanent
//! that enters at the same time doesn't exile it (CR 614.4, 614.12).

use super::*;
use mtg_kernel::eternal_e9b_v1::has_void_counter;

const MOX: &str = "Mox Diamond";
const KAPPA: &str = "Kappa Cannoneer";
const VOIDWALKER: &str = "Dauthi Voidwalker";

/// Who acts, and who owns the Mox.
const SEATS: [(PlayerId, PlayerId); 4] = [(P0, P0), (P0, P1), (P1, P0), (P1, P1)];

fn turn_of(player: PlayerId) -> GameState {
    let mut state = game(&["Lightning Bolt"; 20]);
    state.active_player = player;
    state.priority_player = player;
    state
}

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

/// The game goes on to the question of a Mox Diamond. Returns who is asked for which.
fn asked(state: &mut GameState) -> (PlayerId, ObjectId) {
    match settle(state) {
        Some(Decision::ChooseEffectOption {
            player,
            source,
            option_count: 2,
        }) => {
            assert_ne!(zone(state, source), Zone::Battlefield);
            (player, source)
        }
        other => panic!("expected the question of the Mox, got {other:?}"),
    }
}

/// Answers the question of `mox`, whose controller has one land card in hand.
fn answer(state: &mut GameState, player: PlayerId, mox: ObjectId, discard: bool) {
    assert_eq!(asked(state), (player, mox));
    both(state, |state| {
        act(state, Action::ChooseEffectOption(u16::from(discard)))
    });
}

/// Casts Show and Tell for `caster`. `owner` puts in `own`, the other player `other`. The active
/// player chooses first.
fn show_and_tell(
    state: &mut GameState,
    caster: PlayerId,
    owner: PlayerId,
    own: ObjectId,
    other: ObjectId,
) {
    let spell = put(state, caster, "Show and Tell", Zone::Hand);
    pool(state, caster, &[ManaColor::U], 2);
    cast(state, spell, &[]);
    for player in [caster, caster.opponent()] {
        let card = if player == owner { own } else { other };
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectTargets { player: asked, .. }) if asked == player
        ));
        act(state, Action::ChooseEffectTarget(Target::Object(card)));
    }
}

/// Kappa Cannoneer sees `mox` enter only with a discard.
fn check_kappa(state: &GameState, kappa: ObjectId, mox: ObjectId, discard: bool) {
    let (to, size) = if discard {
        (Zone::Battlefield, (5, 5))
    } else {
        (Zone::Graveyard, (4, 4))
    };
    assert_eq!(zone(state, mox), to);
    assert_eq!(power_toughness(state, kappa), size, "discard: {discard}");
    assert_eq!(
        keyword(state, kappa, Keywords::CANT_BE_BLOCKED),
        discard,
        "discard: {discard}"
    );
}

#[test]
fn issue1764_kappa_cannoneer_sees_a_cast_mox_diamond_only_with_a_discard() {
    for player in [P0, P1] {
        for discard in [false, true] {
            let mut state = turn_of(player);
            let kappa = put(&mut state, player, KAPPA, Zone::Battlefield);
            let land = put(&mut state, player, "Taiga", Zone::Hand);
            let mox = put(&mut state, player, MOX, Zone::Hand);
            cast(&mut state, mox, &[]);
            answer(&mut state, player, mox, discard);
            both(&mut state, settled);
            check_kappa(&state, kappa, mox, discard);
            let land_to = if discard { Zone::Graveyard } else { Zone::Hand };
            assert_eq!(zone(&state, land), land_to);
        }
    }
}

/// Dauthi Voidwalker, Leyline of the Void and Rest in Peace exile the Mox only if they were on the
/// battlefield before. Rest in Peace that enters with it still exiles all graveyards afterwards,
/// with its own trigger.
#[test]
fn issue1764_show_and_tell_puts_an_exiling_card_beside_a_mox_diamond_without_a_discard() {
    for (caster, owner) in SEATS {
        for exiler in [VOIDWALKER, "Leyline of the Void", "Rest in Peace"] {
            for there_before in [false, true] {
                let case = format!(
                    "Show and Tell by {caster:?}, the Mox of {owner:?}, {exiler} there before: \
                     {there_before}"
                );
                let other = owner.opponent();
                let mut state = turn_of(caster);
                let entering = if there_before {
                    put(&mut state, other, exiler, Zone::Battlefield);
                    "Ravenous Baloth"
                } else {
                    exiler
                };
                let entering = put(&mut state, other, entering, Zone::Hand);
                let mox = put(&mut state, owner, MOX, Zone::Hand);
                let land = put(&mut state, owner, "Taiga", Zone::Hand);
                show_and_tell(&mut state, caster, owner, mox, entering);
                assert_eq!(asked(&mut state), (owner, mox));
                assert_eq!(zone(&state, entering), Zone::Hand);
                answer(&mut state, owner, mox, false);
                let to = if there_before {
                    Zone::Exile
                } else {
                    Zone::Graveyard
                };
                assert_eq!(
                    [mox, entering, land].map(|card| zone(&state, card)),
                    [to, Zone::Battlefield, Zone::Hand],
                    "{case}"
                );
                assert_eq!(
                    has_void_counter(&state, mox),
                    there_before && exiler == VOIDWALKER,
                    "{case}"
                );
                both(&mut state, settled);
                let to = if exiler == "Rest in Peace" {
                    Zone::Exile
                } else {
                    to
                };
                assert_eq!(zone(&state, mox), to, "{case}");
            }
        }
    }
}

/// Both players put in a Mox Diamond, and one of them discards a land. The triggers wait for both
/// answers.
#[test]
fn issue1764_show_and_tell_asks_for_two_mox_diamonds_before_any_trigger() {
    for (caster, payer) in SEATS {
        let mut state = turn_of(caster);
        let players = [payer, payer.opponent()];
        let kappas = players.map(|player| put(&mut state, player, KAPPA, Zone::Battlefield));
        let moxen = players.map(|player| put(&mut state, player, MOX, Zone::Hand));
        for player in players {
            put(&mut state, player, "Taiga", Zone::Hand);
        }
        show_and_tell(&mut state, caster, payer, moxen[0], moxen[1]);
        for _ in moxen {
            let (player, mox) = asked(&mut state);
            assert_eq!(mox, moxen[usize::from(player != payer)]);
            assert_eq!(moxen.map(|card| zone(&state, card)), [Zone::Hand; 2]);
            answer(&mut state, player, mox, player == payer);
        }
        both(&mut state, settled);
        check_kappa(&state, kappas[0], moxen[0], true);
        check_kappa(&state, kappas[1], moxen[1], false);
    }
}

/// Goblin Welder returns the Mox. Without a discard the card stays in the graveyard, and Dauthi
/// Voidwalker has nothing to exile there. The sacrificed artifact is exiled.
#[test]
fn issue1764_goblin_welder_leaves_a_mox_diamond_without_a_discard_in_the_graveyard() {
    for (player, owner) in SEATS {
        for voidwalker in [false, true] {
            for discard in [false, true] {
                let mut state = turn_of(player);
                if voidwalker {
                    put(&mut state, owner.opponent(), VOIDWALKER, Zone::Battlefield);
                }
                let welder = put(&mut state, player, "Goblin Welder", Zone::Battlefield);
                let stone = put(&mut state, owner, "Mind Stone", Zone::Battlefield);
                let mox = put(&mut state, owner, MOX, Zone::Graveyard);
                put(&mut state, owner, "Taiga", Zone::Hand);
                let targets = [stone, mox].map(Target::Object);
                activate(&mut state, welder, 0, &targets);
                let generation = state.objects.get(mox).zone_change_count;
                answer(&mut state, owner, mox, discard);
                if !discard {
                    assert_eq!(state.objects.get(mox).zone_change_count, generation);
                }
                both(&mut state, settled);
                let case = format!(
                    "the Welder of {player:?}, the Mox of {owner:?}, Voidwalker: {voidwalker}"
                );
                let to = if discard {
                    Zone::Battlefield
                } else {
                    Zone::Graveyard
                };
                assert_eq!(zone(&state, mox), to, "{case}");
                assert!(!has_void_counter(&state, mox), "{case}");
                assert_eq!(has_void_counter(&state, stone), voidwalker, "{case}");
            }
        }
    }
}

/// Kishla Skimmer draws when a card leaves its controller's graveyard. A Mox without a discard
/// doesn't.
#[test]
fn issue1764_kishla_skimmer_draws_for_a_returned_mox_diamond_only_with_a_discard() {
    for player in [P0, P1] {
        for discard in [false, true] {
            let mut state = turn_of(player);
            put(&mut state, player, "Kishla Skimmer", Zone::Battlefield);
            let welder = put(&mut state, player, "Goblin Welder", Zone::Battlefield);
            let stone = put(&mut state, player, "Mind Stone", Zone::Battlefield);
            let mox = put(&mut state, player, MOX, Zone::Graveyard);
            let land = put(&mut state, player, "Taiga", Zone::Hand);
            let targets = [stone, mox].map(Target::Object);
            activate(&mut state, welder, 0, &targets);
            answer(&mut state, player, mox, discard);
            both(&mut state, settled);
            let hand = &state.players[player.index()].hand;
            assert_eq!(hand.len(), 1);
            assert_eq!(hand.contains(&land), !discard, "discard: {discard}");
        }
    }
}

/// Revolt: Fatal Push destroys a creature with mana value 3 only if a permanent left the
/// battlefield under your control this turn. The Mox never was one.
#[test]
fn issue1764_a_mox_diamond_without_a_discard_is_no_revolt_for_fatal_push() {
    for player in [P0, P1] {
        for revolt in [false, true] {
            let mut state = turn_of(player);
            put(&mut state, player, "Taiga", Zone::Hand);
            let mox = put(&mut state, player, MOX, Zone::Hand);
            let bauble = put(&mut state, player, "Mishra's Bauble", Zone::Battlefield);
            let push = put(&mut state, player, "Fatal Push", Zone::Hand);
            let borrower = put(
                &mut state,
                player.opponent(),
                "Brazen Borrower",
                Zone::Battlefield,
            );
            cast(&mut state, mox, &[]);
            answer(&mut state, player, mox, false);
            assert_eq!(zone(&state, mox), Zone::Graveyard);
            if revolt {
                let target = Target::Player(player.opponent());
                activate(&mut state, bauble, 0, &[target]);
                settled(&mut state);
            }
            pool(&mut state, player, &[ManaColor::B], 0);
            cast(&mut state, push, &[Target::Object(borrower)]);
            both(&mut state, settled);
            let to = if revolt {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            };
            assert_eq!(zone(&state, borrower), to, "revolt: {revolt}");
        }
    }
}

/// A permanent card cast with Serra Paragon is exiled when it is put into the graveyard from the
/// battlefield, and its controller gains 2 life. The Mox never was on the battlefield.
#[test]
fn issue1764_serra_paragon_doesnt_exile_a_mox_diamond_without_a_discard() {
    for player in [P0, P1] {
        let mut state = turn_of(player);
        put(&mut state, player, "Serra Paragon", Zone::Battlefield);
        put(&mut state, player, "Taiga", Zone::Hand);
        let mox = put(&mut state, player, MOX, Zone::Graveyard);
        let before = life(&state, player);
        cast(&mut state, mox, &[]);
        answer(&mut state, player, mox, false);
        both(&mut state, settled);
        assert_eq!(zone(&state, mox), Zone::Graveyard);
        assert_eq!(life(&state, player), before);
    }
}

/// A Voidwalker sees the spell go directly to exile. Its controller can then cast the
/// opponent's card and discard their own land to keep it.
#[test]
fn issue1764_voidwalker_cast_asks_the_new_controller_before_entry() {
    for player in [P0, P1] {
        for discard in [false, true] {
            let owner = player.opponent();
            let mut state = turn_of(owner);
            let walker = put(&mut state, player, VOIDWALKER, Zone::Battlefield);
            let mox = put(&mut state, owner, MOX, Zone::Hand);
            let land = put(&mut state, player, "Taiga", Zone::Hand);
            cast(&mut state, mox, &[]);
            assert!(matches!(
                settle(&mut state),
                Some(Decision::ChooseEffectOption { player, source, option_count: 1 })
                    if player == owner && source == mox
            ));
            assert_eq!(zone(&state, mox), Zone::Stack);
            both(&mut state, |game| act(game, Action::ChooseEffectOption(0)));
            settled(&mut state);
            assert_eq!(zone(&state, mox), Zone::Exile);
            assert!(has_void_counter(&state, mox));
            pass_until(&mut state, |game| {
                game.active_player == player && game.step == Step::Main1
            });
            activate(&mut state, walker, 0, &[]);
            settle_choosing(&mut state, mox);
            cast(&mut state, mox, &[]);
            answer(&mut state, player, mox, discard);
            both(&mut state, settled);
            if discard {
                assert_eq!(zone(&state, mox), Zone::Battlefield);
                assert_eq!(state.objects.get(mox).controller, player);
                assert_eq!(zone(&state, land), Zone::Graveyard);
            } else {
                assert_eq!(zone(&state, mox), Zone::Graveyard);
                assert_eq!(zone(&state, land), Zone::Hand);
            }
        }
    }
}

#[test]
fn issue1764_phelia_gets_a_counter_only_when_the_mox_returns_under_her_control() {
    for (actor, owner) in SEATS {
        let mut state = turn_of(actor);
        let phelia = put(
            &mut state,
            actor,
            "Phelia, Exuberant Shepherd",
            Zone::Battlefield,
        );
        let mox = put(&mut state, owner, MOX, Zone::Battlefield);
        let land = put(&mut state, owner, "Forest", Zone::Hand);
        attack_with(&mut state, vec![phelia], |_, decision| match decision {
            Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(mox))),
            _ => None,
        });
        assert_eq!(zone(&state, mox), Zone::Exile);
        let generation = state.objects.get(mox).zone_change_count;
        both(&mut state, |game| {
            pass_until(game, |s| s.step == Step::End);
            assert_eq!(asked(game), (owner, mox));
            assert_eq!(zone(game, mox), Zone::Exile);
        });
        for discard in [false, true] {
            let mut branch = state.clone();
            both(&mut branch, |game| {
                assert_eq!(asked(game), (owner, mox));
                assert_eq!(zone(game, mox), Zone::Exile);
                assert_eq!(game.objects.get(phelia).counters.plus1_plus1, 0);
                act(game, Action::ChooseEffectOption(u16::from(discard)));
                settled(game);
                assert_eq!(game.objects.get(mox).zone_change_count, generation + 1);
                assert_eq!(
                    zone(game, mox),
                    if discard {
                        Zone::Battlefield
                    } else {
                        Zone::Graveyard
                    }
                );
                assert_eq!(
                    zone(game, land),
                    if discard { Zone::Graveyard } else { Zone::Hand }
                );
                assert_eq!(
                    game.objects.get(phelia).counters.plus1_plus1,
                    i32::from(discard && owner == actor)
                );
            });
        }
    }
}

fn check_return(mut state: GameState, owner: PlayerId, mox: ObjectId, land: ObjectId) {
    assert_eq!(asked(&mut state), (owner, mox));
    assert_eq!(zone(&state, mox), Zone::Exile);
    let generation = state.objects.get(mox).zone_change_count;
    for discard in [false, true] {
        let mut branch = state.clone();
        answer(&mut branch, owner, mox, discard);
        both(&mut branch, settled);
        assert_eq!(branch.objects.get(mox).zone_change_count, generation + 1);
        assert_eq!(
            zone(&branch, mox),
            if discard {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            }
        );
        assert_eq!(
            zone(&branch, land),
            if discard { Zone::Graveyard } else { Zone::Hand }
        );
    }
}

#[test]
fn issue1764_return_from_displacer_kitten_waits_in_exile() {
    for actor in [P0, P1] {
        let mut state = turn_of(actor);
        put(&mut state, actor, "Displacer Kitten", Zone::Battlefield);
        let mox = put(&mut state, actor, MOX, Zone::Battlefield);
        let land = put(&mut state, actor, "Forest", Zone::Hand);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 0);
        cast(&mut state, bolt, &[Target::Player(actor.opponent())]);
        assert!(matches!(
            settle(&mut state),
            Some(Decision::ChooseTargets { .. })
        ));
        act(&mut state, Action::ChooseTarget(Target::Object(mox)));
        check_return(state, actor, mox, land);
    }
}

#[test]
fn issue1764_return_from_flickerwisp_waits_in_exile() {
    for actor in [P0, P1] {
        let mut state = turn_of(actor);
        let owner = actor.opponent();
        let mox = put(&mut state, owner, MOX, Zone::Battlefield);
        let land = put(&mut state, owner, "Forest", Zone::Hand);
        let wisp = put(&mut state, actor, "Flickerwisp", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W, ManaColor::W], 1);
        cast(&mut state, wisp, &[]);
        settle_target(&mut state, Target::Object(mox));
        assert_eq!(zone(&state, mox), Zone::Exile);
        run_until(&mut state, |s| s.step == Step::End, |_, _| None);
        check_return(state, owner, mox, land);
    }
}

#[test]
fn issue1764_return_from_portable_hole_waits_in_exile() {
    for actor in [P0, P1] {
        let mut state = turn_of(actor);
        let owner = actor.opponent();
        let mox = put(&mut state, owner, MOX, Zone::Battlefield);
        let land = put(&mut state, owner, "Forest", Zone::Hand);
        let hole = put(&mut state, actor, "Portable Hole", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 0);
        cast(&mut state, hole, &[]);
        settle_target(&mut state, Target::Object(mox));
        assert_eq!(zone(&state, mox), Zone::Exile);
        let destroy = put(&mut state, actor, "Disenchant", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 1);
        cast(&mut state, destroy, &[Target::Object(hole)]);
        check_return(state, owner, mox, land);
    }
}

#[test]
fn issue1764_yorion_return_cannot_discard_the_same_land_twice() {
    for actor in [P0, P1] {
        let mut state = turn_of(actor);
        let cards = [MOX, MOX].map(|name| put(&mut state, actor, name, Zone::Battlefield));
        let land = put(&mut state, actor, "Forest", Zone::Hand);
        let yorion = put(&mut state, actor, "Yorion, Sky Nomad", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W, ManaColor::U], 3);
        cast(&mut state, yorion, &[]);
        for card in cards {
            assert!(matches!(
                settle(&mut state),
                Some(Decision::ChooseEffectTargets { .. })
            ));
            act(&mut state, Action::ChooseEffectTarget(Target::Object(card)));
        }
        if let Some(Decision::ChooseEffectTargets {
            can_finish: true, ..
        }) = settle(&mut state)
        {
            act(&mut state, Action::FinishEffectSelection);
        }
        settled(&mut state);
        run_until(&mut state, |s| s.step == Step::End, |_, _| None);
        let (owner, first) = asked(&mut state);
        assert_eq!(owner, actor);
        assert!(cards.contains(&first));
        let second = cards.into_iter().find(|&id| id != first).unwrap();
        answer(&mut state, actor, first, true);
        assert!(
            matches!(settle(&mut state), Some(Decision::ChooseEffectOption {
            source, player, option_count: 1
        }) if source == second && player == actor)
        );
        assert_eq!(zone(&state, land), Zone::Graveyard);
        assert_eq!(zone(&state, first), Zone::Exile);
        assert_eq!(zone(&state, second), Zone::Exile);
        both(&mut state, |s| {
            act(s, Action::ChooseEffectOption(0));
            settled(s);
        });
        assert_eq!(zone(&state, first), Zone::Battlefield);
        assert_eq!(zone(&state, second), Zone::Graveyard);
    }
}
