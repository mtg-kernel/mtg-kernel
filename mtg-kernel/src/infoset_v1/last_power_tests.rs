//! Combat triggers that read their source's last power after it left (#1770).
use super::fixed_damage::{after_a_redraw, check_worlds};
use super::*;

const HALANA: &str = "Halana and Alena, Partners";
const BOLT: &str = "Lightning Bolt";
const CURIE: &str = "Curie, Emergent Intelligence";

/// Curie hits the other player, who kills her before the draw resolves.
fn curie_draw(game: &mut GameState, me: PlayerId) {
    let opponent = me.opponent();
    let curie = in_hand(game, me, CURIE);
    let bolt = in_hand(game, opponent, BOLT);
    put(game, curie, Zone::Battlefield);
    pass_turns(game, 2, &[]);
    for _ in 0..40 {
        let decision = advance_until_decision(game);
        if matches!(decision, Decision::CastSpellOrPass { player, .. } if player == opponent)
            && game.stack.len() == 1
        {
            break;
        }
        let action = match decision {
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![curie]),
            _ => reply(&decision, &[]),
        };
        act(game, action).unwrap();
    }
    assert_eq!(game.players[opponent.index()].life, 19);
    assert_eq!(game.stack[0].source, curie);
    keep_a_response(game, me);
    act(game, Action::CastSpell(bolt)).unwrap();
    reply_until(game, &[curie], |g| {
        g.objects.get(bolt).zone == Zone::Graveyard
    });
    assert_eq!(game.objects.get(curie).zone, Zone::Graveyard);
    assert_eq!(game.stack.len(), 1);
    assert_eq!(game.stack[0].source, curie);
}

#[test]
fn issue1770_curie_draws_after_lightning_bolt_kills_her() {
    for me in BOTH {
        let play = |mut game: GameState, at: &str| {
            let before = game.players[me.index()].hand.len();
            settle(&mut game, &[]);
            assert_eq!(game.players[me.index()].hand.len(), before + 1, "{at}");
        };
        let (mut state, lists) = deal(me, &[CURIE], &[BOLT]);
        curie_draw(&mut state, me);
        play(state.clone(), "original");
        for viewer in BOTH {
            // The sixth card has been drawn. Exchange the fifth and last.
            let mut hidden = ["Forest"; 12];
            hidden[0] = CURIE;
            hidden[11] = "Island";
            let mut theirs = ["Island"; 12];
            theirs[0] = BOLT;
            theirs[11] = "Forest";
            let (mut one, public) = deal(me, &hidden, &theirs);
            if viewer == me {
                theirs.swap(4, 11);
            } else {
                hidden.swap(4, 11);
            }
            let (mut two, _) = deal(me, &hidden, &theirs);
            curie_draw(&mut one, me);
            curie_draw(&mut two, me);
            check_alike(&[&one, &two], &public, viewer, "Curie's draw", None);
            for (mode, export) in &EXPORT_MODES[1..] {
                let at = format!("{me:?}, {mode}, {viewer:?}");
                let out = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let game = super::super::super::timestamps::imported(&out, viewer, &at);
                play(game, &at);
            }
        }
    }
}

/// The combat of `me` begins, and the trigger of `partners` waits. It is aimed
/// at `elves`.
fn begin_combat(state: &mut GameState, me: PlayerId, partners: ObjectId, elves: ObjectId) {
    put(state, elves, Zone::Battlefield);
    put(state, partners, Zone::Battlefield);
    reply_until(state, &[elves], |state| !state.stack.is_empty());
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, partners);
    assert_eq!(state.stack[0].targets, [Target::Object(elves)]);
    keep_a_response(state, me);
}

/// The trigger resolves and gives `elves` two counters. They are 1/1, and
/// Halana and Alena had power 2.
fn check_bonus(mut state: GameState, elves: ObjectId, at: &str) {
    settle(&mut state, &[]);
    assert_eq!(crate::engine::effective_power(&state, elves), 3, "{at}");
}

/// The bonus is the same in the original game and in the exports of versions 2
/// to 4, wherever Halana and Alena went.
#[test]
fn issue1770_halana_and_alena_give_their_last_power_in_every_export() {
    let template = import_template();
    for me in BOTH {
        let (mut state, lists) = deal(me, &[HALANA, ELVES], &[BOLT]);
        let partners = in_hand(&state, me, HALANA);
        let elves = in_hand(&state, me, ELVES);
        begin_combat(&mut state, me, partners, elves);
        let died = moved(&state, me, partners, Zone::Graveyard);
        let games = [
            ("exiled", moved(&state, me, partners, Zone::Exile)),
            ("back again", moved(&died, me, partners, Zone::Battlefield)),
            ("died", died),
            ("still there", state),
        ];
        for (position, state) in &games {
            assert_eq!(state.stack.len(), 1, "{position}: the trigger still waits");
            check_bonus(state.clone(), elves, position);
            for (mode, export) in &EXPORT_MODES[1..] {
                for viewer in BOTH {
                    let at = format!("{position}, {me:?}, {mode}, {viewer:?}");
                    let out = export(&token_input(state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let target = number(&out, elves).unwrap();
                    let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                    let loaded = payload
                        .import()
                        .unwrap_or_else(|error| panic!("{at}: {error}"));
                    check_bonus(loaded.game_state().clone(), target, &at);
                }
            }
        }
        check_games(&games, &lists, &format!("{HALANA}, {me:?}"), &[]);
    }
}

/// The opponent does not learn which of two equal cards was used, whether the
/// other one is still in the hand, or how often the card had moved.
#[test]
fn issue1770_the_last_power_shows_no_hidden_card() {
    for me in BOTH {
        let both = [HALANA, HALANA, ELVES];
        let one = [HALANA, "Forest", ELVES, "Forest", "Forest", HALANA];
        let lists = deal(me, &both, &[BOLT]).1;
        let world = |mine: &[&str], redrawn: bool| -> Vec<Game> {
            let (mut state, _) = deal(me, mine, &[BOLT]);
            let partners = after_a_redraw(&mut state, me, HALANA, redrawn);
            let elves = in_hand(&state, me, ELVES);
            begin_combat(&mut state, me, partners, elves);
            let died = moved(&state, me, partners, Zone::Graveyard);
            let mut resolved = died.clone();
            settle(&mut resolved, &[]);
            keep_a_response(&mut resolved, me);
            vec![("the trigger waits", died), ("resolved", resolved)]
        };
        let worlds = [world(&both, false), world(&both, true), world(&one, true)];
        let label = format!("{HALANA}, owner {me:?}");
        check_worlds(&worlds, &lists, me.opponent(), &label);
    }
}

/// Isolate the queue from the stack. Script a departure at the target
/// question, then drain the move so unread-event links cannot mask the bug.
#[test]
fn issue1770_a_queued_trigger_keeps_its_sources_last_power() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[HALANA, ELVES], &[BOLT]);
        let partners = in_hand(&state, me, HALANA);
        let elves = in_hand(&state, me, ELVES);
        put(&mut state, elves, Zone::Battlefield);
        put(&mut state, partners, Zone::Battlefield);
        loop {
            let decision = advance_until_decision(&mut state);
            if matches!(&decision, Decision::ChooseTargets { spell, legal_targets, .. }
                if *spell == partners && legal_targets.contains(&Target::Object(elves)))
            {
                break;
            }
            assert!(
                matches!(decision, Decision::CastSpellOrPass { .. }),
                "{decision:?}"
            );
            act(&mut state, Action::Pass).unwrap();
        }
        put(&mut state, partners, Zone::Graveyard);
        assert!(crate::trigger::capture_triggers_without_sba(&mut state).is_empty());
        let play = |mut game: GameState, target, at: &str| {
            assert!(game.stack.is_empty(), "{at}");
            assert_eq!(crate::engine::queued_triggers_v1(&game).count(), 1, "{at}");
            let decision = advance_until_decision(&mut game);
            assert!(
                matches!(decision, Decision::ChooseTargets { .. }),
                "{at}: {decision:?}"
            );
            act(&mut game, Action::ChooseTarget(Target::Object(target))).unwrap();
            check_bonus(game, target, at);
        };
        play(state.clone(), elves, "original");
        for (mode, export) in &EXPORT_MODES[1..] {
            for viewer in BOTH {
                let at = format!("{me:?}, {mode}, {viewer:?}");
                let out = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let game = super::super::super::timestamps::imported(&out, viewer, &at);
                play(game, number(&out, elves).unwrap(), &at);
            }
        }
    }
}
