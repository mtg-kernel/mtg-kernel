//! A Circle can choose a spell before it becomes a permanent (#1770).
use super::super::super::timestamps::imported;
use super::super::copied_permanent::check_hidden_land_swap;
use super::*;

#[test]
fn issue1770_a_circle_follows_the_spell_it_chose_onto_the_battlefield() {
    let blue = "Circle of Protection: Blue";
    let red = "Circle of Protection: Red";
    for me in BOTH {
        let protected = me.opponent();
        for (circle, spell, color) in [
            (blue, "Delver of Secrets", ManaColor::U),
            (red, "Jackal Pup", ManaColor::R),
        ] {
            let shield = |game: &mut GameState| {
                let source = in_hand(game, me, spell);
                let operator = in_hand(game, protected, circle);
                put(game, operator, Zone::Battlefield);
                announce(game, me, Action::CastSpell(source), &[(color, 1)], &[]);
                reply_until(game, &[], |g| g.priority_player == protected);
                act(game, Action::ActivateAbility(operator, 0)).unwrap();
                // The spell is the only source of that color. The engine
                // makes the one possible choice without a prompt.
                reply_until(game, &[], |g| {
                    g.eternal_v1
                        .as_ref()
                        .is_some_and(|e| !e.s1d.cop_shields.is_empty())
                });
                assert_eq!(game.objects.get(source).zone, Zone::Stack);
                source
            };
            let play = |mut game: GameState, source, at: &str| {
                settle(&mut game, &[]);
                assert_eq!(game.objects.get(source).zone, Zone::Battlefield, "{at}");
                for life in [20, 18] {
                    let damage = ProposedEvent::damage(source, Target::Player(protected), 2);
                    propose_and_commit(&mut game, damage);
                    assert_eq!(game.players[protected.index()].life, life, "{at}");
                }
            };
            for entered in [false, true] {
                let prepare = |game: &mut GameState| {
                    let source = shield(game);
                    if entered {
                        settle(game, &[]);
                    }
                    source
                };
                let (mut game, lists) = deal(me, &[spell], &[circle]);
                let card = prepare(&mut game);
                play(game.clone(), card, "original");
                for viewer in BOTH {
                    for (mode, export) in &EXPORT_MODES[1..] {
                        let at = format!("{circle}, {entered}, {me:?}, {viewer:?}, {mode}");
                        let out = export(&token_input(&game, viewer, &lists))
                            .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                        let loaded = imported(&out, viewer, &at);
                        play(loaded, number(&out, card).unwrap(), &at);
                    }
                }
                check_hidden_land_swap(me, &[spell], &[circle], |g| {
                    prepare(g);
                });
            }
        }
    }
}
