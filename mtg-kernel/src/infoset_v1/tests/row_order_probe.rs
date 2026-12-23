//! Prints what the opponent's export does in pairs of games that differ only in
//! which of two equal cards was cast. Every test fails on purpose, so that its
//! output is shown. Not for a pull request.
use super::{copy_game_starting, hand_card, token_input, EXPORT_MODES};
use crate::agent_bridge_infoset_v1::export_refusal_subclass_v1;
use crate::card_def::card_id_by_name;
use crate::engine::{advance_until_decision, issue_and_step_for_test as act};
use crate::engine::{Action, CastMode, Decision};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::state::{GameState, Target, Zone};

const BOLT: &str = "Lightning Bolt";
const WEATHER: &str = "Weather the Storm";
const DENIAL: &str = "Arcane Denial";
const REMAND: &str = "Remand";
const COMMANDEER: &str = "Commandeer";
const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const RED: [(ManaColor, u8); 1] = [(ManaColor::R, 1)];
const GREEN: [(ManaColor, u8); 2] = [(ManaColor::G, 1), (ManaColor::C, 1)];
const BLUE: [(ManaColor, u8); 2] = [(ManaColor::U, 2), (ManaColor::C, 0)];
const SEVEN: [(ManaColor, u8); 2] = [(ManaColor::U, 2), (ManaColor::C, 5)];

type Game = (GameState, [Vec<u16>; 2]);

/// The first main phase of `first`. `mine` is the hand of `me`.
fn deal(first: PlayerId, me: PlayerId, mine: &[&str], theirs: &[&str]) -> Game {
    let mut lists = [Vec::new(), Vec::new()];
    let mut draws = Vec::new();
    for (player, hand) in [(me, mine), (me.opponent(), theirs)] {
        let names = hand.iter().chain(&["Island"; 6]);
        lists[player.index()] = names.map(|name| card_id_by_name(name).unwrap()).collect();
        draws.extend(hand.iter().map(|_| player));
    }
    (copy_game_starting(&lists, &draws, first), lists)
}

fn pass(state: &mut GameState, times: usize) {
    for _ in 0..times {
        act(state, Action::Pass).unwrap();
        advance_until_decision(state);
    }
}

/// Casts the card number `which` of this name in the player's hand.
fn cast(
    state: &mut GameState,
    player: PlayerId,
    (name, which): (&str, usize),
    mana: &[(ManaColor, u8)],
    mut target: Option<Target>,
) -> ObjectId {
    for &(color, amount) in mana {
        state.players[player.index()].mana_pool[color.pool_index()] = amount;
    }
    let def = card_id_by_name(name).unwrap();
    let hand = state.players[player.index()].hand.iter().copied();
    let card = hand
        .filter(|id| state.objects.get(*id).card_def == def)
        .nth(which)
        .unwrap();
    act(state, Action::CastSpell(card)).unwrap();
    loop {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => break,
            Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Normal),
            Decision::ChooseTargets { .. } if target.is_some() => {
                Action::ChooseTarget(target.take().unwrap())
            }
            other => panic!("{name}: {other:?}"),
        };
        act(state, action).unwrap();
    }
    assert_eq!(target, None, "{name}");
    card
}

/// The opponent takes the Denial with Commandeer. No other spell is left, so
/// it keeps its target. `me` has priority before and after.
fn commandeer(state: &mut GameState, me: PlayerId, denial: ObjectId) {
    let targets = state.stack.last().unwrap().targets.clone();
    pass(state, 1);
    let aim = Some(Target::Object(denial));
    cast(state, me.opponent(), (COMMANDEER, 0), &SEVEN, aim);
    pass(state, 2);
    if let Decision::ChooseEffectTargets { .. } = advance_until_decision(state) {
        act(state, Action::ChooseEffectTarget(targets[0])).unwrap();
        advance_until_decision(state);
    }
    let row = state.stack.last().unwrap();
    assert_eq!((row.source, row.controller), (denial, me.opponent()));
    assert_eq!(row.targets, targets);
}

fn results(state: &GameState, lists: &[Vec<u16>; 2], viewer: PlayerId) -> Vec<String> {
    let result = |(mode, export): (&str, super::ExportModeV1)| {
        let result = match export(&token_input(state, viewer, lists)) {
            Ok(_) => "exports".to_string(),
            Err(error) => format!("{error:?} [{}]", export_refusal_subclass_v1(&error)),
        };
        format!("{mode}: {result}")
    };
    EXPORT_MODES.into_iter().map(result).collect()
}

/// Card 0 is the other card and card 1 the one that went back to the hand.
fn print_pairs(name: &str, play: fn(PlayerId, usize) -> Game) {
    for me in SEATS {
        let [other, same] = [0, 1].map(|which| {
            let (state, lists) = play(me, which);
            results(&state, &lists, me)
        });
        for (other, same) in other.iter().zip(&same) {
            let verdict = if other == same { "EQUAL" } else { "DIFFERENT" };
            println!("PROBE {name} | viewer {me:?} | {verdict}");
            println!("PROBE    other card: {other}");
            println!("PROBE    same card:  {same}");
        }
    }
    panic!("{name}: fails on purpose to show its output");
}

/// Remand returned the first Weather the Storm, and its Storm trigger made a
/// copy. `before`: the second cast comes before Arcane Denial is cast at that
/// copy. Otherwise it comes after.
fn storm_copy(me: PlayerId, which: usize, before: bool) -> Game {
    let opponent = me.opponent();
    let (mut state, lists) = deal(me, me, &[DENIAL, REMAND], &[BOLT, WEATHER, WEATHER]);
    pass(&mut state, 1);
    let aim = Some(Target::Player(me));
    cast(&mut state, opponent, (BOLT, 0), &RED, aim);
    let first = cast(&mut state, opponent, (WEATHER, 0), &GREEN, None);
    pass(&mut state, 1);
    let aim = Some(Target::Object(first));
    cast(&mut state, me, (REMAND, 0), &BLUE, aim);
    pass(&mut state, 4);
    let [_, copy] = state.stack.as_slice() else {
        panic!("{:?}", state.stack);
    };
    assert!(copy.is_copy);
    let aim = Some(Target::Object(copy.source));
    if !before {
        cast(&mut state, me, (DENIAL, 0), &BLUE, aim);
    }
    pass(&mut state, 1);
    let again = cast(&mut state, opponent, (WEATHER, which), &GREEN, None);
    assert_eq!(again == first, which == 1);
    if before {
        pass(&mut state, 1);
        cast(&mut state, me, (DENIAL, 0), &BLUE, aim);
    }
    (state, lists)
}

/// Arcane Denial waits, and Remand returned its target, the first Lightning
/// Bolt. `before`: the second cast comes and resolves before the opponent takes
/// the Denial with Commandeer. Otherwise it comes after and waits.
fn stolen(me: PlayerId, which: usize, before: bool) -> Game {
    let opponent = me.opponent();
    let (mut state, lists) = deal(me, me, &[DENIAL, REMAND], &[BOLT, BOLT, COMMANDEER]);
    let face = Some(Target::Player(me));
    pass(&mut state, 1);
    let first = cast(&mut state, opponent, (BOLT, 0), &RED, face);
    pass(&mut state, 1);
    let aim = Some(Target::Object(first));
    let denial = cast(&mut state, me, (DENIAL, 0), &BLUE, aim);
    cast(&mut state, me, (REMAND, 0), &BLUE, aim);
    pass(&mut state, 2);
    assert_eq!(state.objects.get(first).zone, Zone::Hand);
    if !before {
        commandeer(&mut state, me, denial);
    }
    pass(&mut state, 1);
    let again = cast(&mut state, opponent, (BOLT, which), &RED, face);
    assert_eq!(again == first, which == 1);
    if before {
        pass(&mut state, 2);
        assert_eq!(state.objects.get(again).zone, Zone::Graveyard);
        commandeer(&mut state, me, denial);
    }
    (state, lists)
}

#[test]
fn probe_a0_storm_copy_second_card_after_the_denial() {
    print_pairs("a0", |me, which| storm_copy(me, which, false));
}

#[test]
fn probe_a_storm_copy_second_card_before_the_denial() {
    print_pairs("a", |me, which| storm_copy(me, which, true));
}

#[test]
fn probe_b0_stolen_denial_second_card_after_commandeer() {
    print_pairs("b0", |me, which| stolen(me, which, false));
}

#[test]
fn probe_b_stolen_denial_second_card_before_commandeer() {
    print_pairs("b", |me, which| stolen(me, which, true));
}

/// As in b, and then the Denial has left the stack.
#[test]
fn probe_c_stolen_denial_is_gone() {
    print_pairs("c", |me, which| {
        let (mut state, lists) = stolen(me, which, true);
        pass(&mut state, 2);
        assert!(state.stack.is_empty());
        (state, lists)
    });
}

/// Arcane Denial waits for a face-down spell that Counterspell has countered.
#[test]
fn probe_d_countered_face_down_target() {
    for me in SEATS {
        let opponent = me.opponent();
        let hand = [DENIAL, "Counterspell"];
        let (mut state, lists) = deal(opponent, me, &hand, &["Exalted Angel"]);
        let pool = &mut state.players[opponent.index()].mana_pool;
        pool[ManaColor::C.pool_index()] = 3;
        let angel = hand_card(&state, opponent, card_id_by_name("Exalted Angel").unwrap());
        act(&mut state, Action::CastSpell(angel)).unwrap();
        advance_until_decision(&mut state);
        assert!(state.objects.get(angel).v4.face_down_v1.is_some());
        pass(&mut state, 1);
        let aim = Some(Target::Object(angel));
        cast(&mut state, me, (DENIAL, 0), &BLUE, aim);
        cast(&mut state, me, ("Counterspell", 0), &BLUE, aim);
        pass(&mut state, 2);
        assert_eq!(state.objects.get(angel).zone, Zone::Graveyard);
        assert_eq!(state.stack.len(), 1);
        for result in results(&state, &lists, me) {
            println!("PROBE d | viewer {me:?} | {result}");
        }
    }
    panic!("d: fails on purpose to show its output");
}

/// The Storm trigger of the first Weather the Storm still waits below. Remand
/// returned that card and a third one. Then the opponent takes the Denial and
/// casts one of the three.
#[test]
fn probe_e_the_returned_card_is_the_source_of_a_waiting_trigger() {
    print_pairs("e", |me, which| {
        let opponent = me.opponent();
        let mine = [DENIAL, REMAND, REMAND];
        let theirs = [WEATHER, WEATHER, WEATHER, COMMANDEER];
        let (mut state, lists) = deal(me, me, &mine, &theirs);
        pass(&mut state, 1);
        let first = cast(&mut state, opponent, (WEATHER, 0), &GREEN, None);
        pass(&mut state, 1);
        let aim = Some(Target::Object(first));
        let denial = cast(&mut state, me, (DENIAL, 0), &BLUE, aim);
        pass(&mut state, 1);
        let third = cast(&mut state, opponent, (WEATHER, 1), &GREEN, None);
        for _ in 0..40 {
            if state.stack.len() > 4 {
                pass(&mut state, 1);
            }
        }
        assert_eq!(state.stack.last().unwrap().source, third);
        for card in [first, third] {
            let aim = Some(Target::Object(card));
            cast(&mut state, me, (REMAND, 0), &BLUE, aim);
            pass(&mut state, 2);
            assert_eq!(state.objects.get(card).zone, Zone::Hand);
        }
        assert_eq!(state.stack.len(), 2);
        commandeer(&mut state, me, denial);
        pass(&mut state, 1);
        let again = cast(&mut state, opponent, (WEATHER, which), &GREEN, None);
        assert_eq!(again == first, which == 1);
        (state, lists)
    });
}
