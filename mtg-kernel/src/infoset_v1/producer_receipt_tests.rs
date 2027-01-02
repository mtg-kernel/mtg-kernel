//! Show and Tell, Animate Dead, Recurring Nightmare, Goblin Welder and Oath of
//! Druids (#1728). The engine proves the record of such a cast or ability
//! against the event history again at every step, so an export has to keep
//! each record and its events together.
use super::copied_permanent::{
    activate, cast_free, deal, number, pass_turns, put, reply, reply_until, settle, shown, BOTH,
    THREE,
};
use super::life_payment::in_hand;
use super::*;
use crate::state::{AbilitySourceContractV4, StackItemKind, Step};

const SHOW: &str = "Show and Tell";
const ANIMATE: &str = "Animate Dead";
const NIGHTMARE: &str = "Recurring Nightmare";
const WELDER: &str = "Goblin Welder";
const OATH: &str = "Oath of Druids";
const ENFORCER: &str = "Myr Enforcer";
const ELVES: &str = "Llanowar Elves";
const MOX: &str = "Mox Emerald";
const PETAL: &str = "Lotus Petal";
const BLACK: [(ManaColor, u8); 2] = [(ManaColor::B, 1), (ManaColor::C, 1)];

type Game = (&'static str, GameState);

#[path = "sacrifice_payment_tests.rs"]
mod sacrifice_payment;

#[path = "fixed_damage_tests.rs"]
mod fixed_damage;

#[path = "last_power_tests.rs"]
mod last_power;

#[path = "circle_tests.rs"]
mod circle;

#[path = "undercity_tests.rs"]
mod undercity;

/// The cards whose departure the engine proves, also when the viewer has lost
/// them (#1728, #1733).
const PROVEN_DEPARTURES: [&str; 2] = [ANIMATE, "Mogg Fanatic"];

/// As [`reply`], and pays a cost with the first of `picks` that can pay it.
fn choose(decision: &Decision, picks: &[ObjectId]) -> Action {
    if let Decision::ChooseCostTargets { candidates, .. } = decision {
        let paid = picks.iter().find(|id| candidates.contains(id));
        return Action::ChooseCostTarget(*paid.unwrap_or(&candidates[0]));
    }
    reply(decision, picks)
}

/// `me` announces a spell or an ability, pays for it and has priority again
/// while it waits. The opponent keeps a response, so that no pass is forced.
fn announce(
    state: &mut GameState,
    me: PlayerId,
    action: Action,
    mana: &[(ManaColor, u8)],
    picks: &[ObjectId],
) {
    float(state, me, mana);
    act(state, action).unwrap();
    loop {
        let decision = advance_until_decision(state);
        if matches!(decision, Decision::CastSpellOrPass { .. }) {
            break;
        }
        act(state, choose(&decision, picks)).unwrap();
    }
    assert!(!state.stack.is_empty(), "nothing waits");
    keep_a_response(state, me);
}

fn keep_a_response(state: &mut GameState, me: PlayerId) {
    float(state, me.opponent(), &[(ManaColor::R, 1)]);
}

/// `object` moves to `zone`, and a player has priority again. What waited on
/// the stack still waits.
fn moved(state: &GameState, me: PlayerId, object: ObjectId, zone: Zone) -> GameState {
    let mut state = state.clone();
    put(&mut state, object, zone);
    reply_until(&mut state, &[], |_| true);
    keep_a_response(&mut state, me);
    state
}

/// As [`moved`], after everything on the stack has resolved.
fn moved_and_settled(state: &GameState, me: PlayerId, object: ObjectId, zone: Zone) -> GameState {
    let mut state = moved(state, me, object, zone);
    settle(&mut state, &[]);
    keep_a_response(&mut state, me);
    state
}

fn two_turns_later(state: &GameState, me: PlayerId) -> GameState {
    let mut state = state.clone();
    pass_turns(&mut state, 2, &[]);
    keep_a_response(&mut state, me);
    state
}

/// Plays from `state` to the main phase two turns later. A stop is an error.
fn play_on(mut state: GameState, picks: &[ObjectId]) -> Result<GameState, String> {
    let goal = turns_begun(&state) + 2;
    for _ in 0..200 {
        let decision = advance_until_decision(&mut state);
        if let Decision::Halted { mechanic, .. } = &decision {
            return Err(format!("the game stops: {mechanic:?}"));
        }
        if matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.is_empty()
            && state.step == Step::Main1
            && turns_begun(&state) >= goal
        {
            return Ok(state);
        }
        act(&mut state, choose(&decision, picks))?;
    }
    Err("two turns never passed".into())
}

/// A record that names a stand-in counts no zone change for it.
fn check_mention(out: &InfosetV1, card: AbilitySourceContractV4) -> Result<(), String> {
    let stand_in = matches!(out.handles[card.source.0 as usize], HandleV1::H { .. });
    if stand_in && card.zone_change_count != 0 {
        let name = shown(&out.state, card.source);
        let count = card.zone_change_count;
        return Err(format!("a record names {name} after {count} zone changes"));
    }
    Ok(())
}

/// A stand-in for a card that the viewer no longer follows counts no zone
/// change. The only exceptions are the [`PROVEN_DEPARTURES`] after they have
/// left the battlefield: such a card counts that one departure.
fn check_stand_ins(out: &InfosetV1) -> Result<(), String> {
    let history = &out.state.engine.event_history;
    for (id, object) in out.state.objects.iter() {
        let stand_in = matches!(out.handles[id.0 as usize], HandleV1::H { .. });
        if !stand_in || object.zone_change_count == 0 {
            continue;
        }
        let departures = history.iter().filter(|event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, .. }
                if *object == id)
        });
        let left = (object.zone_change_count, departures.count());
        if !PROVEN_DEPARTURES.contains(&shown(&out.state, id)) || left != (1, 1) {
            return Err(format!("{} counts {left:?}", shown(&out.state, id)));
        }
    }
    for event in history.iter() {
        if let CommittedEvent::CopyProducerAbilityPublishedV1 { publication } = event {
            check_mention(out, publication.source)?;
        }
        if let Some(record) = sacrifice_payment::minsc_record(event) {
            check_mention(out, record.source)?;
            check_mention(out, record.creature)?;
        }
    }
    Ok(())
}

/// One export of `state` loads and plays on like the original. `picks` are
/// the cards to choose, as far as the viewer knows where they are.
fn check_one(
    state: &GameState,
    out: &InfosetV1,
    template: &FastActorSessionV1,
    viewer: PlayerId,
    picks: &[ObjectId],
) -> Result<(), String> {
    check_stand_ins(out)?;
    let (native, exported): (Vec<_>, Vec<_>) = picks
        .iter()
        .filter_map(|&pick| Some((pick, number(out, pick)?)))
        .unzip();
    let payload = PayloadV1::new(out, template, viewer, 0).ok_or("no payload")?;
    let loaded = payload.import()?;
    let expected = public_outcome(&play_on(state.clone(), &native).expect("the original"));
    let seen = public_outcome(&play_on(loaded.game_state().clone(), &exported)?);
    if seen != expected {
        return Err(format!("{seen:?} instead of {expected:?}"));
    }
    Ok(())
}

/// In versions 2 to 4 both players get an export of every game, and it plays
/// on like the original. A failure lists every export that doesn't.
fn check_games(games: &[Game], lists: &[Vec<u16>; 2], label: &str, picks: &[ObjectId]) {
    let template = import_template();
    let mut failed = Vec::new();
    for (position, state) in games {
        for (mode, export) in &EXPORT_MODES[1..] {
            for viewer in BOTH {
                let result = export(&token_input(state, viewer, lists))
                    .map_err(|error| format!("{error:?}"))
                    .and_then(|out| check_one(state, &out, &template, viewer, picks));
                if let Err(error) = result {
                    failed.push(format!("{position}, {mode}, {viewer:?}: {error}"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{label}:\n{}", failed.join("\n"));
}

/// The games look the same to `viewer`, so versions 2 to 4 give the same
/// bytes for all of them. If `between` separates two departures from
/// hand, also check the exact refusal without that decision.
fn check_alike(
    games: &[&GameState],
    lists: &[Vec<u16>; 2],
    viewer: PlayerId,
    label: &str,
    between: Option<&[(usize, usize)]>,
) {
    for (mode, export) in &EXPORT_MODES[1..] {
        let at = format!("{label}, {mode}, {viewer:?}");
        let bytes: Vec<_> = games
            .iter()
            .map(|game| {
                let mut input = token_input(game, viewer, lists);
                if let Some(marks) = between {
                    assert_export_refused(
                        export(&input),
                        RefusalCodeV1::R1,
                        crate::infoset_v1::export::R1_SAME_NAME_BATCH_DETAIL,
                        &at,
                    );
                    input.marks = Some(marks);
                }
                export(&input)
            })
            .map(|out| out.unwrap_or_else(|error| panic!("{at}: {error:?}")).bytes)
            .collect();
        for (index, other) in bytes.iter().enumerate() {
            assert!(*other == bytes[0], "{at} can tell game {index} from game 0");
        }
    }
}

/// Swap a basic land between the unseen hand and the bottom of the
/// library. Both deals use the same deck list. Neither viewer can tell.
fn check_hidden_land(
    me: PlayerId,
    mine: &[&str],
    theirs: &[&str],
    label: &str,
    reach: impl Fn(&mut GameState),
) {
    let mut mine = mine.to_vec();
    let mut theirs = theirs.to_vec();
    mine.resize(11, "Forest");
    mine.push("Swamp");
    theirs.resize(11, "Island");
    theirs.push("Mountain");
    let (mut state, lists) = deal(me, &mine, &theirs);
    reach(&mut state);
    for viewer in BOTH {
        let mut mine = mine.clone();
        let mut theirs = theirs.clone();
        if viewer == me {
            theirs.swap(4, 11);
        } else {
            mine.swap(4, 11);
        }
        let mut other = deal(me, &mine, &theirs).0;
        reach(&mut other);
        check_alike(&[&state, &other], &lists, viewer, label, None);
    }
}

#[test]
fn issue1728_pending_choices_and_returned_cards_keep_hidden_hands_private() {
    for me in BOTH {
        check_hidden_land(me, &[OATH], &["Lightning Bolt", ELVES], OATH, |state| {
            let source = in_hand(state, me, OATH);
            let elves = in_hand(state, me.opponent(), ELVES);
            put(state, source, Zone::Battlefield);
            put(state, elves, Zone::Battlefield);
            reply_until(state, &[], |state| {
                state.active_player == me
                    && state
                        .stack
                        .last()
                        .is_some_and(|row| row.kind == StackItemKind::TriggeredAbility)
            });
            keep_a_response(state, me);
            *state = moved(state, me, source, Zone::Hand);
        });
        check_hidden_land(
            me,
            &[ANIMATE, ENFORCER, PETAL],
            &["Lightning Bolt"],
            ANIMATE,
            |state| {
                let aura = in_hand(state, me, ANIMATE);
                let card = in_hand(state, me, ENFORCER);
                put(state, card, Zone::Graveyard);
                animate(state, me, aura, card);
                cast_free(state, me, PETAL);
                *state = moved_and_settled(state, me, aura, Zone::Hand);
                let [_, trigger] = animate(state, me, aura, card);
                *state = trigger;
            },
        );
        for first in [true, false] {
            check_hidden_land(
                me,
                &[SHOW, ENFORCER],
                &["Lightning Bolt", ELVES],
                SHOW,
                |state| {
                    let spell = in_hand(state, me, SHOW);
                    let card = in_hand(state, me, ENFORCER);
                    announce(state, me, Action::CastSpell(spell), &THREE, &[]);
                    let mut skip = !first;
                    loop {
                        let decision = advance_until_decision(state);
                        if matches!(decision, Decision::ChooseEffectTargets { .. }) {
                            if !skip {
                                break;
                            }
                            skip = false;
                        }
                        act(state, choose(&decision, &[card])).unwrap();
                    }
                },
            );
        }
    }
}

/// Stop at the viewer's hand choice. Count a preceding choice only
/// when the first player actually had the option to decline.
fn show_hand_choice(state: &mut GameState, caster: PlayerId, viewer: PlayerId) -> bool {
    let spell = in_hand(state, caster, SHOW);
    announce(state, caster, Action::CastSpell(spell), &THREE, &[]);
    let mut declined = false;
    for _ in 0..10 {
        let decision = advance_until_decision(state);
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectTargets { player, .. } if player == viewer => return declined,
            Decision::ChooseEffectTargets { player, .. } if player == caster && !declined => {
                declined = true;
                Action::FinishEffectSelection
            }
            other => panic!("expected a Show and Tell hand choice, got {other:?}"),
        };
        act(state, action).unwrap();
    }
    panic!("Show and Tell never asked {viewer:?}");
}

/// Change only the unseen hand. Both payloads must let the viewer put
/// Myr Enforcer onto the battlefield and continue for two turns.
fn check_show_pair(games: [&GameState; 2], lists: &[Vec<u16>; 2], viewer: PlayerId, label: &str) {
    let template = import_template();
    for (mode, export) in &EXPORT_MODES[1..] {
        let at = format!("{label}, {mode}, {viewer:?}");
        let [a, b] = games.map(|game| {
            let out = export(&token_input(game, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let card = in_hand(game, viewer, ENFORCER);
            assert!(number(&out, card).is_some(), "{at}");
            check_one(game, &out, &template, viewer, &[card])
                .unwrap_or_else(|error| panic!("{at}: {error}"));
            out.bytes
        });
        assert!(a == b, "{at}: the hidden hands can be told apart");
    }
}

#[test]
fn issue1728_show_and_tell_hides_a_skipped_choice_and_an_instant() {
    for me in BOTH {
        let opponent = me.opponent();
        // No permanent to offer, or one the caster declines to put in.
        let mut mine = [
            SHOW,
            "Duress",
            "Dark Ritual",
            "Brainstorm",
            "Counterspell",
            ELVES,
        ];
        let (mut skipped, lists) = deal(me, &mine, &[ENFORCER]);
        mine.swap(1, 5);
        let mut declined = deal(me, &mine, &[ENFORCER]).0;
        assert!(!show_hand_choice(&mut skipped, me, opponent));
        assert!(show_hand_choice(&mut declined, me, opponent));
        check_show_pair(
            [&skipped, &declined],
            &lists,
            opponent,
            "skipped or declined",
        );

        // The opponent has red mana in both games. Only one hand can
        // respond with Lightning Bolt before Show and Tell resolves.
        let mut theirs = [
            ELVES,
            "Island",
            "Island",
            "Island",
            "Island",
            "Lightning Bolt",
        ];
        let (mut without, lists) = deal(me, &[SHOW, ENFORCER], &theirs);
        theirs.swap(4, 5);
        let mut with = deal(me, &[SHOW, ENFORCER], &theirs).0;
        assert!(!show_hand_choice(&mut without, me, me));
        assert!(!show_hand_choice(&mut with, me, me));
        check_show_pair([&without, &with], &lists, me, "with or without an instant");
    }
}

/// While Show and Tell waits, both players' exports let it resolve. Each
/// viewer then puts their own card onto the battlefield; the other player's
/// hand is not known, so that player declines. The second player cannot
/// tell even whether the first player has picked a card.
#[test]
fn issue1728_show_and_tell_resolves_in_every_export() {
    for me in BOTH {
        // The first five names in sorted order are all spells that
        // cannot enter. A projected hand still needs a legal choice.
        let theirs = [
            "Lightning Bolt",
            ELVES,
            "Brainstorm",
            "Counterspell",
            "Dark Ritual",
            "Duress",
            "Fireblast",
        ];
        let (mut state, lists) = deal(me, &[SHOW, ENFORCER], &theirs);
        let spell = in_hand(&state, me, SHOW);
        let picks = [
            in_hand(&state, me, ENFORCER),
            in_hand(&state, me.opponent(), ELVES),
        ];
        announce(&mut state, me, Action::CastSpell(spell), &THREE, &[]);
        let label = format!("Show and Tell, {me:?}");
        check_games(&[("it waits", state.clone())], &lists, &label, &picks);

        let template = import_template();
        let mut declined = None;
        for choice in 1..=2 {
            let decision = loop {
                let next = advance_until_decision(&mut state);
                if matches!(next, Decision::ChooseEffectTargets { .. }) {
                    break next;
                }
                assert!(matches!(next, Decision::CastSpellOrPass { .. }));
                act(&mut state, Action::Pass).unwrap();
            };
            if let Some(other) = &declined {
                check_alike(&[&state, other], &lists, me.opponent(), &label, None);
            }
            for (mode, export) in &EXPORT_MODES[1..] {
                for viewer in BOTH {
                    let at = format!("{label}, choice {choice}, {mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let expected = if viewer == me {
                        &state
                    } else {
                        declined.as_ref().unwrap_or(&state)
                    };
                    check_one(expected, &out, &template, viewer, &picks)
                        .unwrap_or_else(|error| panic!("{at}: {error}"));
                }
            }
            if choice == 1 {
                let mut other = state.clone();
                act(&mut other, Action::FinishEffectSelection).unwrap();
                assert!(matches!(
                    advance_until_decision(&mut other),
                    Decision::ChooseEffectTargets { .. }
                ));
                declined = Some(other);
            }
            act(&mut state, choose(&decision, &picks)).unwrap();
        }
        settle(&mut state, &[]);
        for card in picks {
            assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        }
    }
}

/// `me` returns `card` from the graveyard with Animate Dead. Gives the games
/// in which the spell and then its trigger wait; `state` is the game after
/// both.
fn animate(state: &mut GameState, me: PlayerId, aura: ObjectId, card: ObjectId) -> [GameState; 2] {
    announce(state, me, Action::CastSpell(aura), &BLACK, &[card]);
    let spell = state.clone();
    reply_until(state, &[], |state| {
        let top = state.stack.last();
        top.is_some_and(|row| row.kind == StackItemKind::TriggeredAbility)
    });
    keep_a_response(state, me);
    let trigger = state.clone();
    settle(state, &[]);
    for id in [aura, card] {
        assert_eq!(state.objects.get(id).zone, Zone::Battlefield);
    }
    [spell, trigger]
}

/// Animate Dead from its cast until long after it has left. The trigger's
/// record names the Aura that entered. Once the viewer has lost it, one
/// stand-in takes its place in the record, the entry and the departure.
#[test]
fn issue1728_animate_dead_plays_on_in_every_export() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[ANIMATE, ENFORCER, PETAL], &["Lightning Bolt"]);
        let [aura, card] = [ANIMATE, ENFORCER].map(|name| in_hand(&state, me, name));
        put(&mut state, card, Zone::Graveyard);
        let [spell, trigger] = animate(&mut state, me, aura, card);
        let answered = moved(&trigger, me, aura, Zone::Graveyard);
        assert!(!answered.stack.is_empty(), "the trigger still waits");
        // See [`cast_free`]: the last spell cast must not go back to a hand.
        cast_free(&mut state, me, PETAL);
        keep_a_response(&mut state, me);

        let buried = moved_and_settled(&state, me, aura, Zone::Graveyard);
        assert_eq!(buried.objects.get(card).zone, Zone::Graveyard);
        let exiled = moved_and_settled(&buried, me, aura, Zone::Exile);
        let returned = moved_and_settled(&state, me, aura, Zone::Hand);
        let mut again = returned.clone();
        let [again_spell, again_trigger] = animate(&mut again, me, aura, card);
        keep_a_response(&mut again, me);
        let later = two_turns_later(&buried, me);
        let games = [
            ("the spell waits", spell),
            ("the trigger waits", trigger),
            ("the Aura left in response", answered),
            ("on the battlefield", state),
            ("the Aura in a graveyard", buried),
            ("two turns after that", later),
            ("then in exile", exiled),
            ("the Aura in a hand", returned),
            ("cast again", again_spell),
            ("its second trigger waits", again_trigger),
            ("on the battlefield again", again),
        ];
        check_games(&games, &lists, &format!("Animate Dead, {me:?}"), &[]);
    }
}

/// Recurring Nightmare goes back to its owner's hand as a cost, so the
/// opponent loses it before its ability can resolve.
#[test]
fn issue1728_recurring_nightmare_plays_on_in_every_export() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[NIGHTMARE, ENFORCER, ELVES], &["Lightning Bolt"]);
        let [source, card, elves] =
            [NIGHTMARE, ENFORCER, ELVES].map(|name| in_hand(&state, me, name));
        put(&mut state, source, Zone::Battlefield);
        put(&mut state, elves, Zone::Battlefield);
        put(&mut state, card, Zone::Graveyard);
        let ability = Action::ActivateAbility(source, 0);
        announce(&mut state, me, ability.clone(), &[], &[card, elves]);
        assert_eq!(state.objects.get(source).zone, Zone::Hand);
        assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);
        let waits = state.clone();
        let answered = moved(&waits, me, card, Zone::Exile);
        assert!(!answered.stack.is_empty(), "the ability still waits");
        settle(&mut state, &[]);
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        keep_a_response(&mut state, me);

        let back = moved_and_settled(&state, me, source, Zone::Battlefield);
        let mut second = back.clone();
        announce(&mut second, me, ability, &[], &[elves, card]);
        assert_eq!(second.objects.get(card).zone, Zone::Graveyard);
        let mut twice = second.clone();
        settle(&mut twice, &[]);
        assert_eq!(twice.objects.get(elves).zone, Zone::Battlefield);
        keep_a_response(&mut twice, me);
        let games = [
            ("the ability waits", waits),
            ("its target left in response", answered),
            ("its second ability waits", second),
            ("two turns later", two_turns_later(&state, me)),
            ("resolved", state),
            ("on the battlefield again", back),
            ("used twice", twice),
        ];
        check_games(&games, &lists, &format!("Recurring Nightmare, {me:?}"), &[]);
    }
}

/// Goblin Welder's record has to match its own tap, also after the Welder is
/// gone, and both targets of the ability that waits.
#[test]
fn issue1728_goblin_welder_plays_on_in_every_export() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[WELDER, MOX, ENFORCER], &["Lightning Bolt"]);
        let [source, mox, card] = [WELDER, MOX, ENFORCER].map(|name| in_hand(&state, me, name));
        put(&mut state, source, Zone::Battlefield);
        put(&mut state, mox, Zone::Battlefield);
        put(&mut state, card, Zone::Graveyard);
        // The opponent's lands enter, so that nobody has to discard later.
        for land in state.players[me.opponent().index()].hand.clone() {
            if shown(&state, land) == "Island" {
                put(&mut state, land, Zone::Battlefield);
            }
        }
        pass_turns(&mut state, 2, &[]);
        let ability = Action::ActivateAbility(source, 0);
        announce(&mut state, me, ability, &[], &[mox, card]);
        let waits = state.clone();
        let killed = moved(&waits, me, source, Zone::Graveyard);
        let answered = moved(&waits, me, card, Zone::Exile);
        for game in [&killed, &answered] {
            assert!(!game.stack.is_empty(), "the ability still waits");
        }
        settle(&mut state, &[]);
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        assert_eq!(state.objects.get(mox).zone, Zone::Graveyard);
        keep_a_response(&mut state, me);

        // The second use puts Mox Emerald back for Myr Enforcer.
        let mut twice = two_turns_later(&state, me);
        activate(&mut twice, me, source, &[], &[card, mox]);
        assert_eq!(twice.objects.get(mox).zone, Zone::Battlefield);
        let dead = moved_and_settled(&state, me, source, Zone::Graveyard);
        let games = [
            ("the ability waits", waits),
            ("the Welder died in response", killed),
            ("its target left in response", answered),
            ("two turns after it died", two_turns_later(&dead, me)),
            ("the Welder in a graveyard", dead),
            (
                "the Welder in a hand",
                moved_and_settled(&state, me, source, Zone::Hand),
            ),
            (
                "used twice, then in a graveyard",
                moved_and_settled(&twice, me, source, Zone::Graveyard),
            ),
            ("resolved", state),
        ];
        check_games(&games, &lists, &format!("Goblin Welder, {me:?}"), &[]);
    }
}

/// The trigger of Oath of Druids waits while the Oath itself leaves. The
/// player declines to reveal cards.
#[test]
fn issue1728_oath_of_druids_can_leave_while_its_trigger_waits() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[OATH], &["Lightning Bolt", ELVES]);
        let source = in_hand(&state, me, OATH);
        let elves = in_hand(&state, me.opponent(), ELVES);
        put(&mut state, source, Zone::Battlefield);
        put(&mut state, elves, Zone::Battlefield);
        reply_until(&mut state, &[], |state| {
            let top = state.stack.last();
            state.active_player == me
                && top.is_some_and(|row| row.kind == StackItemKind::TriggeredAbility)
        });
        keep_a_response(&mut state, me);
        let games = [
            (
                "it went to a graveyard",
                moved(&state, me, source, Zone::Graveyard),
            ),
            ("the trigger waits", state.clone()),
        ];
        for (position, game) in &games {
            assert!(!game.stack.is_empty(), "{position}");
        }
        check_games(&games, &lists, &format!("Oath of Druids, {me:?}"), &[]);
        let returned = moved(&state, me, source, Zone::Hand);
        assert!(!returned.stack.is_empty());
        check_games(&[("Oath in hand", returned)], &lists, "Oath", &[]);
    }
}

/// Reanimate needs no such record without a copy, so its games already play
/// on. They have to stay that way.
#[test]
fn issue1728_reanimate_still_plays_on_in_every_export() {
    for me in BOTH {
        let mine = ["Reanimate", ENFORCER];
        let (mut state, lists) = deal(me, &mine, &["Lightning Bolt"]);
        let [spell, card] = mine.map(|name| in_hand(&state, me, name));
        put(&mut state, card, Zone::Graveyard);
        let black = [(ManaColor::B, 1)];
        announce(&mut state, me, Action::CastSpell(spell), &black, &[card]);
        let waits = state.clone();
        settle(&mut state, &[]);
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        keep_a_response(&mut state, me);
        let games = [("the spell waits", waits), ("resolved", state)];
        check_games(&games, &lists, &format!("Reanimate, {me:?}"), &[]);
    }
}

/// Two games that look the same to a viewer export the same bytes. The
/// opponent does not learn which of two copies of a card was used, how often
/// it had moved, or whether the other one is still in the hand. The owner
/// learns nothing of the opponent's cards.
#[test]
fn issue1728_the_records_show_neither_player_a_hidden_card() {
    for producer in [ANIMATE, NIGHTMARE] {
        for me in BOTH {
            let both = [producer, producer, PETAL, ELVES, ENFORCER];
            let one = [producer, ELVES, PETAL, "Forest", ENFORCER, producer];
            let theirs = ["Lightning Bolt", "Swamp", "Mountain", "Plains"];
            let others = [
                "Island",
                "Swamp",
                "Island",
                "Mountain",
                "Plains",
                "Lightning Bolt",
            ];
            let lists = deal(me, &both, &theirs).1;
            // The first card goes back into the library and is drawn again.
            // `redrawn` says whether that card is the one used.
            let world = |mine: &[&str], theirs: &[&str], redrawn: bool| {
                let (mut state, _) = deal(me, mine, theirs);
                let first = state.players[me.index()].hand[0];
                put(&mut state, first, Zone::Library);
                propose_and_commit(&mut state, ProposedEvent::draw(me));
                assert_eq!(state.objects.get(first).zone, Zone::Hand);
                let source = *state.players[me.index()]
                    .hand
                    .iter()
                    .find(|&&id| shown(&state, id) == producer && (id == first) == redrawn)
                    .unwrap();
                let [card, elves] = [ENFORCER, ELVES].map(|name| in_hand(&state, me, name));
                put(&mut state, card, Zone::Graveyard);
                let mut seen = Vec::new();
                if producer == ANIMATE {
                    // The owner sees two departures from hand, to the library
                    // and to the stack. Their choice to cast separates them.
                    float(&mut state, me, &BLACK);
                    let marks = cast_mark(&mut state, me, source);
                    let [spell, trigger] = animate(&mut state, me, source, card);
                    seen.push(("the spell waits", spell, Some(marks)));
                    seen.push(("the trigger waits", trigger, None));
                    cast_free(&mut state, me, PETAL);
                    put(&mut state, source, Zone::Hand);
                    settle(&mut state, &[]);
                } else {
                    put(&mut state, source, Zone::Battlefield);
                    put(&mut state, elves, Zone::Battlefield);
                    let ability = Action::ActivateAbility(source, 0);
                    announce(&mut state, me, ability, &[], &[card, elves]);
                    seen.push(("the ability waits", state.clone(), None));
                    settle(&mut state, &[]);
                }
                assert_eq!(state.objects.get(source).zone, Zone::Hand);
                seen.push(("back in hand", state.clone(), None));
                pass_turns(&mut state, 2, &[]);
                seen.push(("two turns later", state, None));
                seen
            };
            let same_to_opponent = vec![
                world(&both, &theirs, false),
                world(&both, &theirs, true),
                world(&one, &theirs, true),
            ];
            // The owner sees the same hand and makes the same decisions.
            // Only the opponent's hidden cards differ.
            let same_to_me = vec![world(&one, &theirs, true), world(&one, &others, true)];
            for (viewer, worlds) in [(me.opponent(), same_to_opponent), (me, same_to_me)] {
                for (position, (when, _, marks)) in worlds[0].iter().enumerate() {
                    let games: Vec<_> = worlds.iter().map(|world| &world[position].1).collect();
                    let label = format!("{producer}, {when}, owner {me:?}");
                    let between = if viewer == me {
                        assert!(
                            worlds.iter().all(|world| world[position].2 == *marks),
                            "{label}"
                        );
                        marks.as_ref().map(|m| &m[..])
                    } else {
                        None
                    };
                    check_alike(&games, &lists, viewer, &label, between);
                }
            }
        }
    }
}

/// The opponent destroys Animate Dead with Assassin's Trophy, and `me` has to
/// choose whether they search for a land. The trigger of the Aura still waits
/// (#1731), and its earlier trigger has a record. In every export the creature
/// is sacrificed afterwards.
#[test]
fn issue1731_a_destroyed_animate_dead_still_takes_its_creature() {
    let trophy = "Assassin's Trophy";
    for me in BOTH {
        let opponent = me.opponent();
        let (mut state, lists) = deal(me, &[ANIMATE, ENFORCER], &[trophy, "Lightning Bolt"]);
        let [aura, card] = [ANIMATE, ENFORCER].map(|name| in_hand(&state, me, name));
        put(&mut state, card, Zone::Graveyard);
        animate(&mut state, me, aura, card);
        pass_turns(&mut state, 1, &[]);

        let spell = in_hand(&state, opponent, trophy);
        float(
            &mut state,
            opponent,
            &[(ManaColor::B, 1), (ManaColor::G, 1)],
        );
        act(&mut state, Action::CastSpell(spell)).unwrap();
        loop {
            let decision = advance_until_decision(&mut state);
            if state.objects.get(aura).zone == Zone::Graveyard {
                assert!(
                    matches!(decision, Decision::ChooseEffectOption { player, .. }
                    if player == me)
                );
                break;
            }
            act(&mut state, choose(&decision, &[aura])).unwrap();
        }
        let mut unread = state.engine.event_log.iter();
        assert!(unread.any(|event| matches!(event,
            CommittedEvent::ZoneChange { object, .. } if *object == aura)));
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);

        let played = play_on(state.clone(), &[]).unwrap();
        assert_eq!(played.objects.get(card).zone, Zone::Graveyard);
        let label = format!("Assassin's Trophy, {me:?}");
        check_games(&[("it asks", state)], &lists, &label, &[]);
    }
}
