//! Mogg Fanatic that was sacrificed for its own damage, and Standstill that
//! was sacrificed for its own trigger (#1733). The game keeps the whole Mogg
//! Fanatic as it left and proves the payment against it at every step. Both
//! records hold how often the card had moved, but not which card it is.
use super::*;

const FANATIC: &str = "Mogg Fanatic";
const MAN: &str = "Absorbing Man";
const BOMBARDMENT: &str = "Goblin Bombardment";
const STANDSTILL: &str = "Standstill";
const BOLT: &str = "Lightning Bolt";
const LOAM: &str = "Life from the Loam";
const HULLBREACHER: &str = "Hullbreacher";

/// How version 1 refuses a game after the sacrifice of a Standstill.
const NO_DEPARTED_OBJECT: &str =
    "generation field `departed_generation` under `SacrificeCompleted` pairs with no object";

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
fn resolve(state: &mut GameState, me: PlayerId, life: i32) {
    settle(state, &[]);
    assert_eq!(state.players[me.opponent().index()].life, life);
    keep_a_response(state, me);
}

/// Mogg Fanatic shoots the opponent, from the sacrifice until it has been
/// used a second time.
#[test]
fn issue1733_mogg_fanatic_plays_on_in_every_export() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[FANATIC], &[BOLT]);
        let source = in_hand(&state, me, FANATIC);
        let target = Target::Player(me.opponent());
        put(&mut state, source, Zone::Battlefield);
        shoot(&mut state, me, source, source, target);
        let waits = state.clone();
        let answered = moved(&waits, me, source, Zone::Exile);
        assert!(!answered.stack.is_empty(), "the damage still waits");
        resolve(&mut state, me, 19);

        let back = moved_and_settled(&state, me, source, Zone::Battlefield);
        let mut second = back.clone();
        shoot(&mut second, me, source, source, target);
        let mut twice = second.clone();
        resolve(&mut twice, me, 18);
        let games = [
            ("the damage waits", waits),
            ("it was exiled in response", answered),
            ("two turns later", two_turns_later(&state, me)),
            (
                "in exile",
                moved_and_settled(&state, me, source, Zone::Exile),
            ),
            (
                "back in a hand",
                moved_and_settled(&state, me, source, Zone::Hand),
            ),
            ("resolved", state),
            ("on the battlefield again", back),
            ("its second damage waits", second),
            (
                "used twice, then in a hand",
                moved_and_settled(&twice, me, source, Zone::Hand),
            ),
            ("used twice", twice),
        ];
        check_games(&games, &lists, &format!("Mogg Fanatic, {me:?}"), &[]);
    }
}

/// The records hold the target too: a creature that dies, leaves in response
/// or goes back to a hidden hand, and the sacrificed Mogg Fanatic itself. This
/// Mogg Fanatic was cast, so the records name that cast as well.
#[test]
fn issue1733_the_targets_of_mogg_fanatic_play_on_in_every_export() {
    for me in BOTH {
        let (mut start, lists) = deal(me, &[FANATIC], &[BOLT, ELVES]);
        let source = in_hand(&start, me, FANATIC);
        let elves = in_hand(&start, me.opponent(), ELVES);
        put(&mut start, elves, Zone::Battlefield);
        let red = [(ManaColor::R, 1)];
        announce(&mut start, me, Action::CastSpell(source), &red, &[]);
        settle(&mut start, &[]);

        let mut killed = start.clone();
        shoot(&mut killed, me, source, source, Target::Object(elves));
        let waits = killed.clone();
        let answered = moved(&waits, me, elves, Zone::Exile);
        assert!(!answered.stack.is_empty(), "the damage still waits");
        let mut missed = answered.clone();
        resolve(&mut missed, me, 20);
        resolve(&mut killed, me, 20);
        assert_eq!(killed.objects.get(elves).zone, Zone::Graveyard);

        let mut itself = start;
        shoot(&mut itself, me, source, source, Target::Object(source));
        let itself_waits = itself.clone();
        resolve(&mut itself, me, 20);
        let games = [
            ("the damage waits", waits),
            ("its target left in response", answered),
            ("it had no target left", missed),
            (
                "the target in a hand",
                moved_and_settled(&killed, me, elves, Zone::Hand),
            ),
            ("the target died", killed),
            ("aimed at itself", itself_waits),
            ("aimed at itself, resolved", itself),
        ];
        check_games(&games, &lists, &format!("Mogg Fanatic, {me:?}"), &[]);
    }
}

/// Absorbing Man is on the battlefield as a copy of the opponent's Goblin
/// Bombardment, in a main phase of `me`.
fn absorbing_game(state: &mut GameState, me: PlayerId) -> ObjectId {
    let man = in_hand(state, me, MAN);
    let donor = in_hand(state, me.opponent(), BOMBARDMENT);
    put(state, donor, Zone::Battlefield);
    put(state, man, Zone::Battlefield);
    pass_turns(state, 1, &[donor]);
    assert_eq!(state.active_player, me);
    assert_eq!(shown(state, man), BOMBARDMENT);
    man
}

/// Absorbing Man sacrifices himself as Goblin Bombardment. His last
/// battlefield appearance must survive the copy ending. V1 refuses copies.
#[test]
fn issue1733_absorbing_man_plays_on_after_sacrificing_himself() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[MAN], &[BOLT, BOMBARDMENT]);
        let man = absorbing_game(&mut state, me);
        shoot(&mut state, me, man, man, Target::Player(me.opponent()));
        assert_eq!(shown(&state, man), MAN);
        let waits = state.clone();
        resolve(&mut state, me, 19);
        let games = [("the damage waits", waits), ("resolved", state)];
        check_games(&games, &lists, MAN, &[]);
        for (position, game) in games {
            let label = format!("{position}, {me:?}");
            for viewer in BOTH {
                assert_export_refused(
                    export_v1_default(&token_input(&game, viewer, &lists)),
                    RefusalCodeV1::R2,
                    "an unregistered tuple holds an object and numbers under `copied_card_defs`",
                    &format!("{label}, v1, {viewer:?}"),
                );
            }
        }
    }
}

/// `me` casts Lotus Petal. `standstill` is sacrificed for that, and
/// the opponent of `me` draws three cards.
fn break_standstill(state: &mut GameState, me: PlayerId, standstill: ObjectId) {
    let drawn = state.players[me.opponent().index()].library.len();
    cast_free(state, me, PETAL);
    assert_eq!(state.objects.get(standstill).zone, Zone::Graveyard);
    let left = state.players[me.opponent().index()].library.len();
    assert_eq!(left + 3, drawn);
    keep_a_response(state, me);
}

/// Standstill of either player, from its sacrifice on. The opponent's lands
/// enter first, so that nobody has to discard later.
#[test]
fn issue1733_standstill_plays_on_in_every_export() {
    for me in BOTH {
        for owner in BOTH {
            let (mine, theirs): (&[&str], &[&str]) = if owner == me {
                (&[PETAL, STANDSTILL], &[BOLT])
            } else {
                (&[PETAL], &[BOLT, STANDSTILL])
            };
            let (mut state, lists) = deal(me, mine, theirs);
            let standstill = in_hand(&state, owner, STANDSTILL);
            put(&mut state, standstill, Zone::Battlefield);
            for card in state.players[me.opponent().index()].hand.clone() {
                if shown(&state, card) == "Island" {
                    put(&mut state, card, Zone::Battlefield);
                }
            }
            break_standstill(&mut state, me, standstill);
            let exiled = moved_and_settled(&state, me, standstill, Zone::Exile);
            let hidden = moved_and_settled(&state, me, standstill, Zone::Hand);
            let back = moved_and_settled(&state, me, standstill, Zone::Battlefield);
            let games = [
                ("two turns later", two_turns_later(&state, me)),
                ("sacrificed", state),
                ("then in exile", exiled),
                ("then in a hand", hidden),
                ("on the battlefield again", back),
            ];
            let label = format!("Standstill of {owner:?}, {me:?} casts");
            check_games(&games, &lists, &label, &[]);
        }
    }
}

/// The first card in the hand of `player` goes back into the library and is
/// drawn again. Gives a card called `name`: that one, or another one.
pub(super) fn after_a_redraw(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    redrawn: bool,
) -> ObjectId {
    let first = state.players[player.index()].hand[0];
    put(state, first, Zone::Library);
    propose_and_commit(state, ProposedEvent::draw(player));
    assert_eq!(state.objects.get(first).zone, Zone::Hand);
    *state.players[player.index()]
        .hand
        .iter()
        .find(|&&id| shown(state, id) == name && (id == first) == redrawn)
        .unwrap()
}

/// Checks each position of `worlds`, which look the same to `viewer`.
pub(super) fn check_worlds(
    worlds: &[Vec<Game>],
    lists: &[Vec<u16>; 2],
    viewer: PlayerId,
    label: &str,
) {
    for (position, (when, _)) in worlds[0].iter().enumerate() {
        let games: Vec<_> = worlds.iter().map(|world| &world[position].1).collect();
        check_alike(&games, lists, viewer, &format!("{label}, {when}"));
    }
}

/// The saved copy of the permanent holds how often it had moved. The opponent
/// does not learn that number, which of two copies was used, or whether the
/// other one is still in the hand. The owner learns nothing of the opponent's
/// cards.
#[test]
fn issue1733_the_saved_fanatic_shows_no_hidden_card() {
    for me in BOTH {
        let both = [FANATIC, FANATIC];
        let one = [FANATIC, "Forest", "Forest", "Forest", "Forest", FANATIC];
        let theirs = [BOLT, "Swamp", "Mountain", "Plains"];
        let others = ["Island", "Swamp", "Island", "Mountain", "Plains", BOLT];
        let lists = deal(me, &both, &theirs).1;
        let world = |mine: &[&str], theirs: &[&str], redrawn: bool| -> Vec<Game> {
            let (mut state, _) = deal(me, mine, theirs);
            let source = after_a_redraw(&mut state, me, FANATIC, redrawn);
            put(&mut state, source, Zone::Battlefield);
            shoot(
                &mut state,
                me,
                source,
                source,
                Target::Player(me.opponent()),
            );
            let waits = state.clone();
            resolve(&mut state, me, 19);
            let resolved = state.clone();
            let hidden = moved_and_settled(&state, me, source, Zone::Hand);
            vec![
                ("the damage waits", waits),
                ("resolved", resolved),
                ("two turns later", two_turns_later(&hidden, me)),
                ("back in the hand", hidden),
            ]
        };
        let same_to_opponent = [
            world(&both, &theirs, false),
            world(&both, &theirs, true),
            world(&one, &theirs, true),
        ];
        let same_to_me = [world(&both, &theirs, false), world(&both, &others, false)];
        let label = format!("{FANATIC}, owner {me:?}");
        check_worlds(&same_to_opponent, &lists, me.opponent(), &label);
        check_worlds(&same_to_me, &lists, me, &label);
    }
}

/// As above, for a Standstill that was sacrificed. The opponent of its owner
/// does not learn which of two it was or how often it had moved.
#[test]
fn issue1733_the_sacrificed_standstill_shows_no_hidden_card() {
    for me in BOTH {
        let both = [STANDSTILL, STANDSTILL, PETAL];
        let one = [STANDSTILL, "Forest", PETAL, "Forest", "Forest", STANDSTILL];
        let lists = deal(me, &both, &[BOLT]).1;
        let world = |mine: &[&str], redrawn: bool| -> Vec<Game> {
            let (mut state, _) = deal(me, mine, &[BOLT]);
            let source = after_a_redraw(&mut state, me, STANDSTILL, redrawn);
            put(&mut state, source, Zone::Battlefield);
            break_standstill(&mut state, me, source);
            let hidden = moved_and_settled(&state, me, source, Zone::Hand);
            vec![("sacrificed", state), ("back in the hand", hidden)]
        };
        let worlds = [world(&both, false), world(&both, true), world(&one, true)];
        let label = format!("{STANDSTILL}, owner {me:?}");
        check_worlds(&worlds, &lists, me.opponent(), &label);
    }
}

/// Both players pass until the drawer is asked whether to
/// dredge `loam` instead of drawing.
pub(super) fn until_the_dredge_question(state: &mut GameState, loam: ObjectId) {
    loop {
        let decision = advance_until_decision(state);
        if let Decision::ChooseEffectTargets { legal_targets, .. } = &decision {
            assert_eq!(*legal_targets, [Target::Object(loam)]);
            return;
        }
        let priority = matches!(decision, Decision::CastSpellOrPass { .. });
        assert!(priority, "{decision:?}");
        act(state, Action::Pass).unwrap();
    }
}

/// `me` casts Lotus Petal, and `standstill` is sacrificed for that. Gives the
/// game before the first draw and after one finished draw. At both places the
/// opponent of `me` may dredge `loam`.
fn standstill_asks(
    state: &GameState,
    me: PlayerId,
    standstill: ObjectId,
    loam: ObjectId,
) -> Vec<Game> {
    let mut first = state.clone();
    let petal = in_hand(&first, me, PETAL);
    announce(&mut first, me, Action::CastSpell(petal), &[], &[]);
    until_the_dredge_question(&mut first, loam);
    assert_eq!(first.objects.get(standstill).zone, Zone::Graveyard);
    let mut second = first.clone();
    act(&mut second, Action::FinishEffectSelection).unwrap();
    until_the_dredge_question(&mut second, loam);
    vec![("before the first draw", first), ("after one draw", second)]
}

/// Checks a Standstill of either player while its draws ask about dredge. The
/// loaded game goes on with either answer. With `hullbreacher`, `me` gets a
/// Treasure for each draw that isn't replaced by dredge.
fn check_standstill_asks(hullbreacher: bool) {
    for me in BOTH {
        for owner in BOTH {
            let (mut mine, mut theirs) = (vec![PETAL], vec![LOAM]);
            if owner == me {
                mine.push(STANDSTILL);
            } else {
                theirs.push(STANDSTILL);
            }
            if hullbreacher {
                mine.push(HULLBREACHER);
            }
            let (mut state, lists) = deal(me, &mine, &theirs);
            let drawer = me.opponent();
            let standstill = in_hand(&state, owner, STANDSTILL);
            put(&mut state, standstill, Zone::Battlefield);
            let loam = in_hand(&state, drawer, LOAM);
            put(&mut state, loam, Zone::Graveyard);
            if hullbreacher {
                let hullbreacher = in_hand(&state, me, HULLBREACHER);
                put(&mut state, hullbreacher, Zone::Battlefield);
            }
            for card in state.players[drawer.index()].hand.clone() {
                put(&mut state, card, Zone::Battlefield);
            }
            let games = standstill_asks(&state, me, standstill, loam);
            let [first, second] = [&games[0].1, &games[1].1].map(|game| {
                let mine = game.players[me.index()].battlefield.iter();
                let treasures = mine.filter(|&&id| shown(game, id) == "Treasure Token");
                (
                    game.players[drawer.index()].library.len(),
                    treasures.count(),
                )
            });
            let drawn = usize::from(!hullbreacher);
            assert_eq!(second, (first.0 - drawn, first.1 + 1 - drawn));
            let label =
                format!("Standstill of {owner:?}, {me:?} casts, Hullbreacher: {hullbreacher}");
            let answers: [&[ObjectId]; 2] = [&[], &[loam]];
            for picks in answers {
                check_games(&games, &lists, &label, picks);
            }
            for (position, game) in &games {
                for viewer in BOTH {
                    let (mode, export) = &EXPORT_MODES[0];
                    assert_export_refused(
                        export(&token_input(game, viewer, &lists)),
                        RefusalCodeV1::R2,
                        NO_DEPARTED_OBJECT,
                        &format!("{label}, {position}, {mode}, {viewer:?}"),
                    );
                }
            }
        }
    }
}

/// The trigger of Standstill compares the row in which its draws started with
/// its source before every answer. Version 1 refuses these games as before.
#[test]
fn issue1733_standstill_that_asks_about_dredge_plays_on_in_every_export() {
    check_standstill_asks(false);
}

/// As above, while Hullbreacher replaces the draws that dredge doesn't.
#[test]
fn issue1733_standstill_with_dredge_and_hullbreacher_plays_on_in_every_export() {
    check_standstill_asks(true);
}

/// While its draws ask about dredge, the opponent of its owner doesn't learn
/// which of two Standstills was sacrificed or how often it had moved.
#[test]
fn issue1733_standstill_that_asks_about_dredge_shows_no_hidden_card() {
    for me in BOTH {
        let both = [STANDSTILL, STANDSTILL, PETAL];
        let one = [STANDSTILL, "Forest", PETAL, "Forest", "Forest", STANDSTILL];
        let lists = deal(me, &both, &[LOAM]).1;
        let world = |mine: &[&str], redrawn: bool| -> Vec<Game> {
            let (mut state, _) = deal(me, mine, &[LOAM]);
            let source = after_a_redraw(&mut state, me, STANDSTILL, redrawn);
            put(&mut state, source, Zone::Battlefield);
            let loam = in_hand(&state, me.opponent(), LOAM);
            put(&mut state, loam, Zone::Graveyard);
            standstill_asks(&state, me, source, loam)
        };
        let worlds = [world(&both, false), world(&both, true), world(&one, true)];
        let label = format!("{STANDSTILL} asks about dredge, owner {me:?}");
        check_worlds(&worlds, &lists, me.opponent(), &label);
    }
}

/// Both viewers' exports of this version refuse the saved permanent.
fn check_snapshot_refused(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    (mode, export): &(&str, ExportModeV1),
    label: &str,
) {
    for viewer in BOTH {
        assert_export_refused(
            export(&token_input(state, viewer, lists)),
            RefusalCodeV1::R2,
            "generation field `zone_change_count` under `snapshot` pairs with no object",
            &format!("{label}, {mode}, {viewer:?}"),
        );
    }
}

/// Version 1 stays as it is: it refuses these games in the same words.
#[test]
fn issue1733_version_1_still_refuses_mogg_fanatic() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[FANATIC], &[BOLT]);
        let source = in_hand(&state, me, FANATIC);
        put(&mut state, source, Zone::Battlefield);
        shoot(
            &mut state,
            me,
            source,
            source,
            Target::Player(me.opponent()),
        );
        let waits = state.clone();
        resolve(&mut state, me, 19);
        let games = [("the damage waits", waits), ("resolved", state)];
        check_games(&games, &lists, MAN, &[]);
        for (position, game) in games {
            check_snapshot_refused(
                &game,
                &lists,
                &EXPORT_MODES[0],
                &format!("{position}, {me:?}"),
            );
        }
    }
}

const TOP: &str = "Sensei's Divining Top";

/// The Top leaves before its draw. Its last appearance still identifies
/// the ability asking about dredge, whichever answer the player gives.
fn top_asks(state: &mut GameState, me: PlayerId) -> ObjectId {
    let top = in_hand(state, me, TOP);
    let loam = in_hand(state, me, LOAM);
    put(state, top, Zone::Battlefield);
    put(state, loam, Zone::Graveyard);
    announce(state, me, Action::ActivateAbility(top, 1), &[], &[]);
    put(state, top, Zone::Graveyard);
    until_the_dredge_question(state, loam);
    loam
}

#[test]
fn issue1769_top_leaves_before_dredge() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[TOP, LOAM], &[BOLT]);
        let loam = top_asks(&mut state, me);
        let games = [("the Top is gone", state)];
        check_games(&games, &lists, TOP, &[]);
        check_games(&games, &lists, TOP, &[loam]);
    }
}

#[test]
fn issue1733_absorbing_man_keeps_hidden_hands_private() {
    for me in BOTH {
        check_hidden_land(me, &[MAN], &[BOLT, BOMBARDMENT], MAN, |state| {
            let man = absorbing_game(state, me);
            shoot(state, me, man, man, Target::Player(me.opponent()));
        });
    }
}

#[test]
fn issue1769_top_keeps_hidden_hands_private() {
    for me in BOTH {
        check_hidden_land(me, &[TOP, LOAM], &[BOLT], TOP, |state| {
            top_asks(state, me);
        });
    }
}
