use super::copied_permanent::{
    deal, number, pass_turns, put, reply, reply_until, settle, shown, BOTH,
};
use super::life_payment::in_hand;
use super::*;
use crate::state::{AbilitySourceContractV4, StackItemKind, Step};

const ANIMATE: &str = "Animate Dead";
const ENFORCER: &str = "Myr Enforcer";
const ELVES: &str = "Llanowar Elves";
const BLACK: [(ManaColor, u8); 2] = [(ManaColor::B, 1), (ManaColor::C, 1)];

type Game = (&'static str, GameState);

#[path = "sacrifice_payment_tests.rs"]
mod sacrifice_payment;

#[path = "fixed_damage_tests.rs"]
mod fixed_damage;

#[path = "last_power_tests.rs"]
mod last_power;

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
/// bytes for all of them.
fn check_alike(games: &[&GameState], lists: &[Vec<u16>; 2], viewer: PlayerId, label: &str) {
    for (mode, export) in &EXPORT_MODES[1..] {
        let at = format!("{label}, {mode}, {viewer:?}");
        let bytes: Vec<_> = games
            .iter()
            .map(|game| export(&token_input(game, viewer, lists)))
            .map(|out| out.unwrap_or_else(|error| panic!("{at}: {error:?}")).bytes)
            .collect();
        for (index, other) in bytes.iter().enumerate() {
            assert!(*other == bytes[0], "{at} can tell game {index} from game 0");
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
