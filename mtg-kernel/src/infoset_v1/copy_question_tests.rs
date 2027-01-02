//! Export before Phyrexian Metamorph enters, including the copy question itself.
use super::copied_permanent::{deal, pass_turns, put, settle, shown, BOTH};
use super::life_payment::in_hand;
use super::*;

const COPY: &str = "Phyrexian Metamorph";
const EXHUME: &str = "Exhume";
const ELVES: &str = "Llanowar Elves";
const BIRDS: &str = "Birds of Paradise";
const WELDER: &str = "Goblin Welder";
const BLACK: &[(ManaColor, u8)] = &[(ManaColor::B, 1), (ManaColor::C, 1)];

fn wait_for_exhume(game: &mut GameState, me: PlayerId, picks: bool, donor: bool) {
    let them = me.opponent();
    let spell = in_hand(game, me, EXHUME);
    let card = in_hand(game, me, COPY);
    put(game, card, Zone::Graveyard);
    if donor {
        let elves = in_hand(game, them, ELVES);
        put(game, elves, Zone::Battlefield);
    }
    if picks {
        for (owner, name) in [(me, BIRDS), (them, BIRDS), (them, WELDER)] {
            let other = in_hand(game, owner, name);
            put(game, other, Zone::Graveyard);
        }
    }
    float(game, me, BLACK);
    float(game, them, &[(ManaColor::R, 1)]);
    act(game, Action::CastSpell(spell)).unwrap();
    assert!(matches!(
        advance_until_decision(game),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(game.stack.last().unwrap().source, spell);
}

/// Stop at the copy menu, or after the 0/0 has died if there was no donor.
fn resolve_exhume(game: &mut GameState, me: PlayerId, picks: bool, donor: bool) -> ObjectId {
    let card = *game.players[me.index()]
        .graveyard
        .iter()
        .find(|&&id| shown(game, id) == COPY)
        .unwrap();
    let generation = game.objects.get(card).zone_change_count;
    let mut answered = 0;
    for _ in 0..16 {
        let decision = advance_until_decision(game);
        let action = match decision {
            Decision::CastSpellOrPass { .. } if !game.stack.is_empty() => Action::Pass,
            Decision::CastSpellOrPass { .. } if !donor => {
                assert_eq!(game.objects.get(card).zone, Zone::Graveyard);
                assert_eq!(game.objects.get(card).zone_change_count, generation + 2);
                return card;
            }
            Decision::ChooseEffectTargets { source, player, .. } if source == card => {
                assert!(donor);
                assert_eq!(player, me);
                assert_eq!(answered, if picks { 2 } else { 0 });
                return card;
            }
            Decision::ChooseEffectTargets {
                legal_targets,
                player,
                ..
            } if picks => {
                let (owner, name) = [(me, COPY), (me.opponent(), BIRDS)][answered];
                assert_eq!(owner, player);
                assert_eq!(legal_targets.len(), 2);
                answered += 1;
                let pick = legal_targets.into_iter().find(|target| {
                    matches!(target, Target::Object(id) if shown(game, *id) == name)
                });
                Action::ChooseEffectTarget(pick.unwrap())
            }
            other => panic!("unexpected Exhume decision {other:?}"),
        };
        act(game, action).unwrap();
    }
    panic!("Exhume did not resolve");
}

#[test]
fn issue1728_exhume_on_the_stack_reaches_the_copy_menu_or_finishes() {
    for me in BOTH {
        for (picks, donor) in [(false, true), (true, true), (false, false)] {
            let theirs = ["Lightning Bolt", ELVES, BIRDS, WELDER];
            let (mut game, lists) = deal(me, &[EXHUME, COPY, BIRDS], &theirs);
            wait_for_exhume(&mut game, me, picks, donor);
            let play = |mut state: GameState| {
                let card = resolve_exhume(&mut state, me, picks, donor);
                if donor {
                    let elves = state.players[me.opponent().index()].battlefield[0];
                    assert_eq!(shown(&state, elves), ELVES);
                    act(&mut state, Action::ChooseEffectTarget(Target::Object(elves))).unwrap();
                    settle(&mut state, &[]);
                    assert_eq!(shown(&state, card), ELVES);
                    assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
                    if picks {
                        let others = &state.players[me.opponent().index()].battlefield;
                        assert!(others.iter().any(|&id| shown(&state, id) == BIRDS));
                    }
                }
                pass_turns(&mut state, 1, &[]);
            };
            play(game.clone());
            for viewer in BOTH {
                for (mode, export) in &EXPORT_MODES[1..] {
                    let at = format!("Exhume {me:?} {picks} {donor} {viewer:?} {mode}");
                    let out = export(&token_input(&game, viewer, &lists))
                        .unwrap_or_else(|err| panic!("{at}: {err:?}"));
                    play(super::super::timestamps::imported(&out, viewer, &at));
                }
            }
        }
    }
}
