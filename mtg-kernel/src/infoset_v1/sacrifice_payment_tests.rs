//! Goblin Bombardment and Minsc & Boo after another creature was sacrificed
//! (#1769). While their damage waits, the engine proves that sacrifice against
//! the event history at every step.
use super::*;

const BOMBARDMENT: &str = "Goblin Bombardment";
const MINSC: &str = "Minsc & Boo, Timeless Heroes";
const CHANGELING: &str = "Webweaver Changeling";
const BOLT: &str = "Lightning Bolt";

/// The two cards in Minsc & Boo's record of a sacrifice.
#[derive(serde::Deserialize)]
pub(super) struct MinscRecord {
    pub(super) source: AbilitySourceContractV4,
    pub(super) creature: AbilitySourceContractV4,
}

pub(super) fn minsc_record(event: &CommittedEvent) -> Option<MinscRecord> {
    use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
    let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
        return None;
    };
    let JournalV1::MinscSacrifice(record) = &**journal else {
        return None;
    };
    Some(serde_json::from_value(serde_json::to_value(record).unwrap()).unwrap())
}

/// `me` uses the ability of `source`, sacrifices `cost` for it and has
/// priority again while the damage waits.
fn shoot(state: &mut GameState, me: PlayerId, source: ObjectId, cost: ObjectId, target: Target) {
    act(state, Action::ActivateAbility(source, 0)).unwrap();
    loop {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => break,
            Decision::ChooseTargets { .. } => Action::ChooseTarget(target),
            Decision::ChooseCostTargets { .. } => Action::ChooseCostTarget(cost),
            other => panic!("no answer for {other:?}"),
        };
        act(state, action).unwrap();
    }
    assert_eq!(state.objects.get(cost).zone, Zone::Graveyard);
    assert_eq!(state.stack.len(), 1);
    keep_a_response(state, me);
}

/// The damage of [`shoot`] resolves.
fn resolve(state: &mut GameState, me: PlayerId) {
    settle(state, &[]);
    assert_eq!(state.players[me.opponent().index()].life, 19);
    keep_a_response(state, me);
}

/// Goblin Bombardment sacrifices Llanowar Elves. While the damage waits, its
/// payment has to match the sacrifice of the same creature. Once Goblin
/// Bombardment has left, the damage uses the last record of it.
#[test]
fn issue1769_goblin_bombardment_plays_on_in_every_export() {
    let template = import_template();
    for me in BOTH {
        let (mut state, lists) = deal(me, &[BOMBARDMENT, ELVES], &[BOLT]);
        let [source, elves] = [BOMBARDMENT, ELVES].map(|name| in_hand(&state, me, name));
        put(&mut state, source, Zone::Battlefield);
        put(&mut state, elves, Zone::Battlefield);
        shoot(&mut state, me, source, elves, Target::Player(me.opponent()));
        let waits = state.clone();
        let died = moved(&waits, me, source, Zone::Graveyard);
        let exiled = moved(&waits, me, elves, Zone::Exile);
        let hidden = moved(&waits, me, elves, Zone::Hand);
        for game in [&died, &exiled, &hidden] {
            assert!(!game.stack.is_empty(), "the damage still waits");
        }
        // The waiting ability names a card in a hidden hand here, so an export
        // may be refused. One that is given has to play on.
        for (mode, export) in &EXPORT_MODES[1..] {
            for viewer in BOTH {
                let at = format!("the creature is in a hand, {me:?}, {mode}, {viewer:?}");
                match export(&token_input(&hidden, viewer, &lists)) {
                    Err(ExportErrorV1::Refused { .. }) => {}
                    Err(error) => panic!("{at}: {error:?}"),
                    Ok(out) => check_one(&hidden, &out, &template, viewer, &[])
                        .unwrap_or_else(|error| panic!("{at}: {error}")),
                }
            }
        }
        resolve(&mut state, me);
        let games = [
            ("the damage waits", waits),
            ("Goblin Bombardment left in response", died),
            ("the creature was exiled in response", exiled),
            ("two turns later", two_turns_later(&state, me)),
            ("resolved", state),
        ];
        check_games(&games, &lists, &format!("Goblin Bombardment, {me:?}"), &[]);
    }
}

/// Minsc & Boo are on the battlefield with Boo. `me` also controls `other`
/// and the opponent Llanowar Elves. Gives Minsc & Boo, Boo, `other` and the
/// Elves.
fn minsc_game(me: PlayerId, other: &str) -> (GameState, [Vec<u16>; 2], [ObjectId; 4]) {
    let (mut state, lists) = deal(me, &[MINSC, other], &[BOLT, ELVES]);
    let minsc = in_hand(&state, me, MINSC);
    let mine = in_hand(&state, me, other);
    let theirs = in_hand(&state, me.opponent(), ELVES);
    let zone = if other == "Life from the Loam" {
        Zone::Graveyard
    } else {
        Zone::Battlefield
    };
    put(&mut state, mine, zone);
    put(&mut state, theirs, Zone::Battlefield);
    let mana = [(ManaColor::R, 1), (ManaColor::G, 1), (ManaColor::C, 2)];
    announce(&mut state, me, Action::CastSpell(minsc), &mana, &[]);
    settle(&mut state, &[]);
    let boo = *state.players[me.index()]
        .battlefield
        .iter()
        .find(|&&id| shown(&state, id) == "Boo Token")
        .expect("Boo entered");
    (state, lists, [minsc, boo, mine, theirs])
}

/// Minsc & Boo sacrifice `cost`, and their trigger waits with `target`.
fn fling(state: &mut GameState, me: PlayerId, minsc: ObjectId, cost: ObjectId, target: ObjectId) {
    act(state, Action::ActivateAbility(minsc, 1)).unwrap();
    reply_until(state, &[cost, target], |state| {
        let top = state.stack.last();
        top.is_some_and(|row| row.kind == StackItemKind::TriggeredAbility)
    });
    assert!(!state.players[me.index()].battlefield.contains(&cost));
    assert!(matches!(&state.stack[..], [row] if row.targets == [Target::Object(target)]));
    keep_a_response(state, me);
}

/// Minsc & Boo sacrifice Boo, or a changeling, which is a Hamster too. Their
/// trigger has to match that sacrifice and the record of its own target. Boo
/// no longer exists when the damage waits. The changeling is a card in the
/// graveyard.
#[test]
fn issue1769_minsc_and_boo_play_on_in_every_export() {
    for me in BOTH {
        for token in [true, false] {
            let (mut state, lists, [minsc, boo, changeling, elves]) = minsc_game(me, CHANGELING);
            let cost = if token { boo } else { changeling };
            fling(&mut state, me, minsc, cost, elves);
            let waits = state.clone();
            let left = moved(&waits, me, minsc, Zone::Graveyard);
            let missed = moved(&waits, me, elves, Zone::Exile);
            settle(&mut state, &[]);
            assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);
            keep_a_response(&mut state, me);
            let mut games = vec![
                ("Minsc & Boo left in response", left),
                ("the target left in response", missed),
                ("the damage waits", waits.clone()),
                ("resolved", state),
            ];
            if !token {
                let exiled = moved(&waits, me, changeling, Zone::Exile);
                games.insert(0, ("the changeling was exiled in response", exiled));
            }
            for (position, game) in &games {
                assert_eq!(game.stack.is_empty(), *position == "resolved", "{position}");
            }
            let label = format!("Minsc & Boo, {me:?}, sacrificed Boo: {token}");
            check_games(&games, &lists, &label, &[]);
        }
    }
}

/// Bolt kills Minsc in response to the damage trigger. Its draw still needs
/// the same source as the sacrifice when the player answers the dredge prompt.
#[test]
fn issue1769_minsc_leaves_before_boos_draw_asks_about_dredge() {
    for me in BOTH {
        let (mut state, lists, [minsc, boo, loam, elves]) = minsc_game(me, "Life from the Loam");
        fling(&mut state, me, minsc, boo, elves);
        let opponent = me.opponent();
        let bolt = in_hand(&state, opponent, BOLT);
        act(&mut state, Action::Pass).unwrap();
        announce(&mut state, opponent, Action::CastSpell(bolt), &[], &[minsc]);
        fixed_damage::until_the_dredge_question(&mut state, loam);
        assert_eq!(state.objects.get(minsc).zone, Zone::Graveyard);
        assert!(state.players[me.index()].library.len() >= 4);
        let games = [("after Minsc left, while choosing dredge", state)];
        let answers: [&[ObjectId]; 2] = [&[], &[loam]];
        for picks in answers {
            check_games(&games, &lists, &format!("Minsc, {me:?}, {picks:?}"), picks);
        }
    }
}

/// A creature that is no Hamster leaves no such record, so these games already
/// play on. They have to stay that way.
#[test]
fn issue1769_minsc_and_boo_still_play_on_after_sacrificing_elves() {
    for me in BOTH {
        let (mut state, lists, [minsc, _, mine, theirs]) = minsc_game(me, ELVES);
        fling(&mut state, me, minsc, mine, theirs);
        let waits = state.clone();
        settle(&mut state, &[]);
        assert_eq!(state.objects.get(theirs).zone, Zone::Graveyard);
        keep_a_response(&mut state, me);
        let games = [("the damage waits", waits), ("resolved", state)];
        check_games(&games, &lists, &format!("Minsc & Boo, {me:?}"), &[]);
    }
}

/// The opponent does not learn which of two Llanowar Elves was sacrificed, how
/// often it had moved, or whether the other one is still in the hand. The
/// player who sacrificed it learns nothing of the opponent's cards.
#[test]
fn issue1769_the_payment_shows_no_hidden_card() {
    for me in BOTH {
        let both = [ELVES, ELVES, BOMBARDMENT];
        let one = [ELVES, "Forest", BOMBARDMENT, "Forest", "Forest", ELVES];
        let theirs = [BOLT, "Swamp", "Mountain", "Plains"];
        let others = ["Island", "Swamp", "Island", "Mountain", "Plains", BOLT];
        let lists = deal(me, &both, &theirs).1;
        // The first card goes back into the library and is drawn again.
        // `redrawn` says whether that card is the one sacrificed.
        let world = |mine: &[&str], theirs: &[&str], redrawn: bool| -> Vec<Game> {
            let (mut state, _) = deal(me, mine, theirs);
            let first = state.players[me.index()].hand[0];
            put(&mut state, first, Zone::Library);
            propose_and_commit(&mut state, ProposedEvent::draw(me));
            assert_eq!(state.objects.get(first).zone, Zone::Hand);
            let elves = *state.players[me.index()]
                .hand
                .iter()
                .find(|&&id| shown(&state, id) == ELVES && (id == first) == redrawn)
                .unwrap();
            let source = in_hand(&state, me, BOMBARDMENT);
            put(&mut state, source, Zone::Battlefield);
            put(&mut state, elves, Zone::Battlefield);
            shoot(&mut state, me, source, elves, Target::Player(me.opponent()));
            let waits = state.clone();
            let died = moved(&waits, me, source, Zone::Graveyard);
            resolve(&mut state, me);
            let hidden = moved_and_settled(&state, me, elves, Zone::Hand);
            vec![
                ("the damage waits", waits),
                ("Goblin Bombardment left in response", died),
                ("resolved", state),
                ("two turns later", two_turns_later(&hidden, me)),
                ("the creature back in the hand", hidden),
            ]
        };
        let same_to_opponent = vec![
            world(&both, &theirs, false),
            world(&both, &theirs, true),
            world(&one, &theirs, true),
        ];
        let same_to_me = vec![world(&both, &theirs, false), world(&both, &others, false)];
        for (viewer, worlds) in [(me.opponent(), same_to_opponent), (me, same_to_me)] {
            for (position, (when, _)) in worlds[0].iter().enumerate() {
                let games: Vec<_> = worlds.iter().map(|world| &world[position].1).collect();
                let label = format!("Goblin Bombardment, {when}, used by {me:?}");
                check_alike(&games, &lists, viewer, &label, None);
            }
        }
    }
}
