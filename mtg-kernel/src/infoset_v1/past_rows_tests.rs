//! Exports of games whose saved rows name a card by something that has already
//! happened: a discard, a chosen name, a Class level, a cast. Most rows are of
//! no use once the card is hidden again, and no export may tell the opponent
//! which hidden card one of them means.
use super::copied_permanent::{activate, cast, deal, reply, shown, BOTH};
use super::life_payment::in_hand;
use super::*;

const LOOTING: &str = "Faithless Looting";
const BOLT: &str = "Lightning Bolt";
const RED: [(ManaColor, u8); 1] = [(ManaColor::R, 1)];
const ONE: [(ManaColor, u8); 1] = [(ManaColor::C, 1)];
const TWO: [(ManaColor, u8); 1] = [(ManaColor::C, 2)];
const DISCARD_DETAIL: &str =
    "an unregistered tuple holds an object and numbers under `resolution_effect_discards`";

/// Replies until a player has priority and the stack is empty. A choice of
/// cards or targets takes the first of `picks` that it offers.
fn resolve(state: &mut GameState, picks: &[ObjectId]) {
    for _ in 0..200 {
        let decision = advance_until_decision(state);
        let offered = |cards: &[ObjectId]| -> Vec<ObjectId> {
            let picks = picks.iter().copied();
            picks.filter(|pick| cards.contains(pick)).collect()
        };
        let action = match &decision {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::Discard { count, choices, .. } => {
                let mut cards = offered(choices);
                cards.truncate(*count as usize);
                assert_eq!(cards.len(), *count as usize, "{choices:?}");
                Action::Discard(cards)
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                Action::ChooseCostTarget(offered(candidates)[0])
            }
            other => reply(other, picks),
        };
        act(state, action).unwrap();
    }
    panic!("the stack never emptied");
}

/// The cards called `name` in the hand of `player`.
fn all_in_hand(state: &GameState, player: PlayerId, name: &str) -> Vec<ObjectId> {
    let hand = state.players[player.index()].hand.iter().copied();
    hand.filter(|&id| shown(state, id) == name).collect()
}

/// Every export after version 1 works for both players and plays on like the
/// original. Version 1 refuses with `detail`.
fn check_later_versions(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    detail: &str,
    next: Next,
) {
    for viewer in BOTH {
        assert_export_refused(
            export_v1_default(&token_input(state, viewer, lists)),
            RefusalCodeV1::R2,
            detail,
            &format!("{label}, v1, {viewer:?}"),
        );
    }
    check_exports(state, lists, label, next, |mode, _| mode != "v1");
}

/// The rows of discarded cards in `state`, as they are saved.
fn discard_rows(state: &GameState) -> &[(PlayerId, usize, ObjectId)] {
    match &state.eternal_v1 {
        Some(saved) => &saved.s1b.resolution_effect_discards,
        None => &[],
    }
}

/// Each exported row still matches its zone change in the history, and it
/// names `hidden`, a card the opponent of `me` can't follow, as a stand-in.
fn check_discard_rows(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    me: PlayerId,
    hidden: &[ObjectId],
) {
    let rows = discard_rows(state);
    assert!(!rows.is_empty(), "{label}");
    for &(mode, export) in &EXPORT_MODES[1..] {
        for viewer in BOTH {
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = export(&token_input(state, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let shown_rows = discard_rows(&out.state);
            assert_eq!(shown_rows.len(), rows.len(), "{at}");
            for (&(player, place, card), &(was_player, was_place, was)) in
                shown_rows.iter().zip(rows)
            {
                assert_eq!((player, place), (was_player, was_place), "{at}");
                let event = &out.state.engine.event_history[place];
                assert!(
                    matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Hand, .. }
                        if *object == card),
                    "{at}: {event:?}"
                );
                if viewer != me && hidden.contains(&was) {
                    let handle = &out.handles[card.0 as usize];
                    assert!(matches!(handle, HandleV1::H { .. }), "{at}: {handle:?}");
                }
            }
        }
    }
}

/// Faithless Looting, a discard spell, cycling and Force of Will each write
/// rows that last until the next turn. Both players' exports work at once, and
/// they play on past the end of the turn.
#[test]
fn issue1730_a_discard_or_a_card_exiled_as_a_cost_exports() {
    for me in BOTH {
        let opponent = me.opponent();
        for play in [LOOTING, "Hymn to Tourach", "Unearth", "Force of Will"] {
            let mine = [play, BOLT, "Sol Ring", "Swamp", "Swamp"];
            let (mut state, lists) = match play {
                "Force of Will" => deal(me, &["Sol Ring"], &[play, "Brainstorm", BOLT]),
                _ => deal(me, &mine, &[BOLT, "Sol Ring"]),
            };
            let label = format!("{play}, {me:?}");
            let expected = match play {
                LOOTING => {
                    let picks = [BOLT, "Sol Ring"].map(|name| in_hand(&state, me, name));
                    float(&mut state, me, &RED);
                    let spell = in_hand(&state, me, play);
                    act(&mut state, Action::CastSpell(spell)).unwrap();
                    resolve(&mut state, &picks);
                    2
                }
                "Hymn to Tourach" => {
                    float(&mut state, me, &[(ManaColor::B, 2)]);
                    let spell = in_hand(&state, me, play);
                    act(&mut state, Action::CastSpell(spell)).unwrap();
                    advance_until_decision(&mut state);
                    act(&mut state, Action::ChooseTarget(Target::Player(opponent))).unwrap();
                    resolve(&mut state, &[]);
                    2
                }
                "Unearth" => {
                    let card = in_hand(&state, me, play);
                    activate(&mut state, me, card, &TWO, &[]);
                    1
                }
                _ => {
                    let ring = in_hand(&state, me, "Sol Ring");
                    let [force, pitched] =
                        [play, "Brainstorm"].map(|name| in_hand(&state, opponent, name));
                    float(&mut state, me, &ONE);
                    act(&mut state, Action::CastSpell(ring)).unwrap();
                    advance_until_decision(&mut state);
                    act(&mut state, Action::Pass).unwrap();
                    advance_until_decision(&mut state);
                    act(&mut state, Action::CastSpell(force)).unwrap();
                    while !matches!(
                        advance_until_decision(&mut state),
                        Decision::CastSpellOrPass { .. }
                    ) {
                        let decision = advance_until_decision(&mut state);
                        let action = match &decision {
                            Decision::ChooseCastMode { .. } => {
                                Action::ChooseCastMode(engine::CastMode::Alternative)
                            }
                            Decision::ChooseCostTargets { .. } => Action::ChooseCostTarget(pitched),
                            other => reply(other, &[ring]),
                        };
                        act(&mut state, action).unwrap();
                    }
                    assert_eq!(state.objects.get(pitched).zone, Zone::Exile);
                    // The opponent keeps a response, so that no pass is forced.
                    float(&mut state, opponent, &RED);
                    let at = format!("{label}, waiting");
                    check_later_versions(&state, &lists, &at, DISCARD_DETAIL, Next::Settle);
                    float(&mut state, opponent, &[(ManaColor::R, 0)]);
                    resolve(&mut state, &[]);
                    assert_eq!(state.objects.get(ring).zone, Zone::Graveyard);
                    1
                }
            };
            assert_eq!(discard_rows(&state).len(), expected, "{label}");
            check_discard_rows(&state, &lists, &label, me, &[]);
            check_later_versions(&state, &lists, &label, DISCARD_DETAIL, Next::Priority);
            check_later_versions(&state, &lists, &label, DISCARD_DETAIL, Next::Turns(2));
        }
    }
}

/// One of two equal cards is discarded and goes back to the hand in the same
/// turn. Then one of the two is cast. The opponent can't tell which one it is,
/// so their exports are the same, and the row names a stand-in.
#[test]
fn issue1730_a_discarded_card_that_is_back_in_the_hand_stays_hidden() {
    let mine = [LOOTING, BOLT, BOLT, "Regrowth", "Sol Ring"];
    for me in BOTH {
        let lists = deal(me, &mine, &[]).1;
        let [mut same, mut other] = [0, 1].map(|_| {
            let (mut state, _) = deal(me, &mine, &[]);
            let discarded = all_in_hand(&state, me, BOLT)[0];
            let ring = in_hand(&state, me, "Sol Ring");
            float(&mut state, me, &RED);
            let looting = in_hand(&state, me, LOOTING);
            act(&mut state, Action::CastSpell(looting)).unwrap();
            resolve(&mut state, &[discarded, ring]);
            let green = [(ManaColor::G, 1), (ManaColor::C, 1)];
            let regrowth = in_hand(&state, me, "Regrowth");
            cast(&mut state, me, regrowth, &green, &[discarded]);
            assert_eq!(state.objects.get(discarded).zone, Zone::Hand);
            state
        });
        let label = format!("{me:?}, back in the hand");
        let bolts = all_in_hand(&same, me, BOLT);
        assert_eq!(bolts.len(), 2);
        let discarded = bolts
            .iter()
            .copied()
            .find(|id| discard_rows(&same).iter().any(|row| row.2 == *id))
            .unwrap();
        let equal = bolts.into_iter().find(|&id| id != discarded).unwrap();
        check_discard_rows(&same, &lists, &label, me, &[discarded]);
        check_later_versions(&same, &lists, &label, DISCARD_DETAIL, Next::Turns(1));
        for (state, bolt) in [(&mut same, discarded), (&mut other, equal)] {
            float(state, me, &RED);
            act(state, Action::CastSpell(bolt)).unwrap();
            advance_until_decision(state);
            act(state, Action::ChooseTarget(Target::Player(me.opponent()))).unwrap();
            resolve(state, &[]);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
        }
        let label = format!("{me:?}, one is cast");
        check_discard_rows(&same, &lists, &label, me, &[discarded]);
        check_discard_rows(&other, &lists, &label, me, &[discarded]);
        same_for_the_opponent([&same, &other], &lists, me, &label);
        for state in [&same, &other] {
            check_later_versions(state, &lists, &label, DISCARD_DETAIL, Next::Turns(1));
        }
    }
}

/// The opponent of `me` can't tell the two games apart: each version gives
/// them the same bytes, or refuses both games in the same words.
fn same_for_the_opponent(games: [&GameState; 2], lists: &[Vec<u16>; 2], me: PlayerId, label: &str) {
    for (mode, export) in EXPORT_MODES {
        let [one, two] = games.map(|state| {
            let out = export(&token_input(state, me.opponent(), lists));
            out.map(|out| out.bytes)
        });
        assert!(one == two, "{label}, {mode}: the opponent can tell");
        if mode != "v1" {
            assert!(one.is_ok(), "{label}, {mode}: {:?}", one.err());
        }
    }
}
