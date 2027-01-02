//! Painter's Servant chooses its color as it enters (614.12). One that had no
//! ability then is never asked, and an exported game agrees with that for both
//! players (#1449). The exports themselves didn't change.
use super::{copy_game_starting, hand_card, pass_until_stack_empty, token_input, EXPORT_MODES};
use crate::card_def::{card_id_by_name, mana_color_mask};
use crate::engine::{self, advance_until_decision, issue_and_step_for_test, Action, Decision};
use crate::event::{propose_and_commit, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor::{self, C, R, U, W};
use crate::state::{GameState, Target, Zone};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const PAINTER: &str = "Painter's Servant";
const DRESS: &str = "Dress Down";
/// Red's place in WUBRG order.
const RED: u16 = 3;

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn act(state: &mut GameState, action: Action) {
    issue_and_step_for_test(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// `me`'s first main phase with two Painters and a Disenchant in hand. The other
/// player holds a Dress Down.
fn game(me: PlayerId) -> (GameState, [Vec<u16>; 2]) {
    let mut lists = [vec![id("Island"); 6], vec![id("Island"); 6]];
    let mine = [PAINTER, PAINTER, "Disenchant"];
    for (slot, name) in lists[me.index()].iter_mut().zip(mine) {
        *slot = id(name);
    }
    lists[me.opponent().index()][0] = id(DRESS);
    let draws = [vec![me; 3], vec![me.opponent()]].concat();
    (copy_game_starting(&lists, &draws, me), lists)
}

/// `player` casts `name` for exactly `mana`, and it resolves. Returns the next
/// decision.
fn cast(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    mana: &[(ManaColor, u8)],
    target: Option<ObjectId>,
) -> Decision {
    for &(color, amount) in mana {
        state.players[player.index()].mana_pool[color.pool_index()] = amount;
    }
    let spell = hand_card(state, player, id(name));
    act(state, Action::CastSpell(spell));
    if let Some(target) = target {
        act(state, Action::ChooseTarget(Target::Object(target)));
    }
    pass_until_stack_empty(state)
}

fn cast_painter(state: &mut GameState, me: PlayerId) -> Decision {
    cast(state, me, PAINTER, &[(C, 2)], None)
}

fn disenchant(state: &mut GameState, me: PlayerId, target: ObjectId) -> Decision {
    let decision = cast(state, me, "Disenchant", &[(W, 1), (C, 1)], Some(target));
    assert_eq!(state.objects.get(target).zone, Zone::Graveyard);
    decision
}

type Mark = (usize, usize);

/// The other player casts Dress Down in `me`'s main phase. Keep each
/// player's priority decision between the two Painter casts so that the
/// export can tell which of the two left the stack first.
fn opponent_casts_dress_down(state: &mut GameState, me: PlayerId) -> (ObjectId, [Mark; 2]) {
    let mark = |s: &GameState| {
        (
            s.engine.event_history.len(),
            s.observation_journal.notes().len(),
        )
    };
    let mut marks = [mark(state); 2];
    let them = me.opponent();
    let dress = hand_card(state, them, id(DRESS));
    act(state, Action::Pass);
    let decision = advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player, .. } if player == them),
        "{decision:?}"
    );
    marks[them.index()] = mark(state);
    cast(state, them, DRESS, &[(U, 1), (C, 1)], None);
    assert_eq!(state.objects.get(dress).zone, Zone::Battlefield);
    (dress, marks)
}

/// `me`'s Painters in play.
fn painters(state: &GameState, me: PlayerId) -> Vec<ObjectId> {
    let mine = state.players[me.index()].battlefield.iter().copied();
    mine.filter(|&object| state.objects.get(object).card_def == id(PAINTER))
        .collect()
}

/// How many of them have chosen red, and how many nothing.
fn chosen(state: &GameState, me: PlayerId) -> (usize, usize) {
    let all = painters(state, me);
    let with = |color: Option<ManaColor>| {
        all.iter()
            .filter(|&&object| state.objects.get(object).v4.chosen_color == color)
            .count()
    };
    (with(Some(R)), with(None))
}

/// The color of each of them, with what every Painter adds.
fn masks(state: &GameState, me: PlayerId) -> Vec<u8> {
    painters(state, me)
        .into_iter()
        .map(|object| engine::object_color_mask(state, object))
        .collect()
}

fn asks_for_a_color(decision: &Decision, me: PlayerId) -> bool {
    matches!(decision, Decision::ChooseEffectOption { player, option_count: 5, .. }
        if *player == me)
}

/// No color is asked for now, and an answer is refused.
fn asks_nothing(state: &mut GameState, at: &str) {
    let decision = advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{at}: {decision:?}"
    );
    for option in 0..5 {
        let answer = Action::ChooseEffectOption(option);
        assert!(issue_and_step_for_test(state, answer).is_err(), "{at}");
    }
}

/// Passes until Dress Down is sacrificed in the end step.
fn until_dress_down_is_gone(state: &mut GameState) {
    for _ in 0..100 {
        let in_play = state
            .objects
            .iter()
            .any(|(_, live)| live.card_def == id(DRESS) && live.zone == Zone::Battlefield);
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() && !in_play => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            other => panic!("unexpected decision: {other:?}"),
        };
        act(state, action);
    }
    panic!("Dress Down stays");
}

/// Exports the game for both players in every version, and hands over each
/// exported game after saving and loading it. A version may refuse the game only if
/// it refuses it too when each Painter and Lair has a color. Returns how
/// many exports there were.
fn each_export(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    marks: Option<&[Mark; 2]>,
    check: impl Fn(GameState, PlayerId, &str),
) -> usize {
    let mut colored = state.clone();
    for me in SEATS {
        for &object in &state.players[me.index()].battlefield {
            if ![id(PAINTER), id("Valgavoth's Lair")].contains(&state.objects.get(object).card_def)
            {
                continue;
            }
            let v4 = &mut colored.objects.get_mut(object).v4;
            v4.chosen_color = v4.chosen_color.or(Some(R));
        }
    }
    let mut exports = 0;
    for viewer in SEATS {
        let marks = marks.map(|pair| std::slice::from_ref(&pair[viewer.index()]));
        let mut input = token_input(state, viewer, lists);
        let mut control = token_input(&colored, viewer, lists);
        input.marks = marks;
        control.marks = marks;
        for (mode, export) in EXPORT_MODES {
            let at = format!("{viewer:?}, {mode}");
            match export(&input) {
                Ok(out) => {
                    let saved = serde_json::to_value(&out.state).unwrap();
                    check(serde_json::from_value(saved).unwrap(), viewer, &at);
                    exports += 1;
                }
                Err(error) => assert!(export(&control).is_err(), "{at}: {error:?}"),
            }
        }
    }
    exports
}

#[test]
fn issue1449_exports_keep_lair_without_a_color_after_blood_moon() {
    for me in SEATS {
        let mut lists = [vec![id("Island"); 6], vec![id("Island"); 6]];
        let cards = ["Blood Moon", "Valgavoth's Lair", "Disenchant"];
        for (slot, name) in lists[me.index()].iter_mut().zip(cards) {
            *slot = id(name);
        }
        let mut state = copy_game_starting(&lists, &[me; 3], me);
        let moon = hand_card(&state, me, id(cards[0]));
        let lair = hand_card(&state, me, id(cards[1]));
        cast(&mut state, me, cards[0], &[(R, 1), (C, 2)], None);
        act(&mut state, Action::PlayLand(lair));
        asks_nothing(&mut state, "under Blood Moon");
        disenchant(&mut state, me, moon);
        asks_nothing(&mut state, "after Blood Moon");
        let exports = each_export(&state, &lists, None, |mut game, _, at| {
            asks_nothing(&mut game, at);
            let land = game.players[me.index()]
                .battlefield
                .iter()
                .find(|&&object| game.objects.get(object).card_def == id(cards[1]))
                .unwrap();
            assert_eq!(game.objects.get(*land).v4.chosen_color, None, "{at}");
        });
        assert!(exports > 0, "{me:?}");
    }
}

/// The opponent's Dress Down is in play as the Painter is cast. No exported game
/// asks for its color, whether Dress Down leaves by itself or is destroyed. A second
/// Painter that is cast in the exported game chooses as usual.
#[test]
fn issue1449_exports_never_ask_a_painter_cast_under_dress_down() {
    for me in SEATS {
        let (mut state, lists) = game(me);
        let (dress, _) = opponent_casts_dress_down(&mut state, me);
        let decision = cast_painter(&mut state, me);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        assert_eq!(chosen(&state, me), (0, 1));

        let exports = each_export(&state, &lists, None, |mut game, _, at| {
            asks_nothing(&mut game, at);
            until_dress_down_is_gone(&mut game);
            asks_nothing(&mut game, at);
            assert_eq!(chosen(&game, me), (0, 1), "{me:?}, {at}");
        });
        assert!(exports > 0, "{me:?}, under Dress Down");

        let mut later = state.clone();
        until_dress_down_is_gone(&mut later);
        asks_nothing(&mut later, "after the end step");
        let exports = each_export(&later, &lists, None, |mut game, _, at| {
            asks_nothing(&mut game, at);
            assert_eq!(chosen(&game, me), (0, 1), "{me:?}, {at}");
        });
        assert!(exports > 0, "{me:?}, after the end step");

        disenchant(&mut state, me, dress);
        asks_nothing(&mut state, "after Disenchant");
        let exports = each_export(&state, &lists, None, |mut game, viewer, at| {
            asks_nothing(&mut game, at);
            assert_eq!(chosen(&game, me), (0, 1), "{me:?}, {at}");
            // The other player can't see the second Painter in `me`'s hand.
            if viewer == me {
                let decision = cast_painter(&mut game, me);
                assert!(asks_for_a_color(&decision, me), "{at}: {decision:?}");
                act(&mut game, Action::ChooseEffectOption(RED));
                asks_nothing(&mut game, at);
                assert_eq!(chosen(&game, me), (1, 1), "{me:?}, {at}");
            }
        });
        assert!(exports > 0, "{me:?}, after Disenchant");
    }
}

/// One Painter chose red before Dress Down came, and one was cast under it. The
/// exported game keeps the red, also while Dress Down is in play (613.6), and asks for
/// no second color.
#[test]
fn issue1449_exports_keep_a_chosen_color_beside_a_painter_without_one() {
    let red = mana_color_mask(R);
    for me in SEATS {
        let (mut state, lists) = game(me);
        let decision = cast_painter(&mut state, me);
        assert!(asks_for_a_color(&decision, me), "{decision:?}");
        act(&mut state, Action::ChooseEffectOption(RED));
        advance_until_decision(&mut state);
        assert_eq!(masks(&state, me), [red]);

        let (dress, marks) = opponent_casts_dress_down(&mut state, me);
        cast_painter(&mut state, me);
        let exports = each_export(&state, &lists, Some(&marks), |game, _, at| {
            assert_eq!(chosen(&game, me), (1, 1), "{me:?}, {at}");
            assert_eq!(masks(&game, me), [red, red], "{me:?}, {at}");
        });
        assert!(exports > 0, "{me:?}, under Dress Down");

        disenchant(&mut state, me, dress);
        asks_nothing(&mut state, "after Disenchant");
        assert_eq!(masks(&state, me), [red, red]);
        let exports = each_export(&state, &lists, Some(&marks), |mut game, _, at| {
            asks_nothing(&mut game, at);
            assert_eq!(chosen(&game, me), (1, 1), "{me:?}, {at}");
            assert_eq!(masks(&game, me), [red, red], "{me:?}, {at}");
        });
        assert!(exports > 0, "{me:?}, after Disenchant");
    }
}

/// This pins the late prompt kept since December.
/// Dress Down entered from hand before this Painter was cast, so CR 614.12a
/// gives it no choice. The export follows the engine's known limitation.
#[test]
fn issue1449_an_export_at_an_owed_question_still_asks() {
    for me in SEATS {
        let (mut ordinary, lists) = game(me);
        let mut state = ordinary.clone();
        let decision = cast_painter(&mut ordinary, me);
        assert!(asks_for_a_color(&decision, me), "{decision:?}");

        let dress = hand_card(&state, me.opponent(), id(DRESS));
        let entry = ProposedEvent::zone_change(dress, Zone::Battlefield);
        propose_and_commit(&mut state, entry);
        pass_until_stack_empty(&mut state);
        let decision = cast_painter(&mut state, me);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        let decision = disenchant(&mut state, me, dress);
        assert!(asks_for_a_color(&decision, me), "{decision:?}");

        for viewer in SEATS {
            for (mode, export) in EXPORT_MODES {
                let at = format!("{me:?}, {viewer:?}, {mode}");
                match export(&token_input(&state, viewer, &lists)) {
                    Ok(out) => {
                        let saved = serde_json::to_value(&out.state).unwrap();
                        let mut game: GameState = serde_json::from_value(saved).unwrap();
                        let decision = advance_until_decision(&mut game);
                        assert!(asks_for_a_color(&decision, me), "{at}: {decision:?}");
                        act(&mut game, Action::ChooseEffectOption(RED));
                        assert_eq!(chosen(&game, me), (1, 0), "{at}");
                    }
                    Err(error) => assert!(
                        export(&token_input(&ordinary, viewer, &lists)).is_err(),
                        "{at}: {error:?}"
                    ),
                }
            }
        }
    }
}

/// `me`'s Abhorrent Oculus manifests a Painter in the other player's upkeep, and
/// `me` turns it face up there. It didn't enter then, so it chooses no color, and no
/// exported game asks for one.
#[test]
fn issue1449_exports_never_ask_a_painter_turned_face_up() {
    for me in SEATS {
        let mut lists = [vec![id("Island"); 8], vec![id("Island"); 8]];
        // The Painter is one of the top two cards, with or without a first draw.
        lists[me.index()][0] = id("Abhorrent Oculus");
        lists[me.index()][2] = id(PAINTER);
        let mut state = copy_game_starting(&lists, &[me], me);
        let oculus = hand_card(&state, me, id("Abhorrent Oculus"));
        let entry = ProposedEvent::zone_change(oculus, Zone::Battlefield);
        propose_and_commit(&mut state, entry);
        let (painter, _) = state
            .objects
            .iter()
            .find(|(_, live)| live.card_def == id(PAINTER))
            .unwrap();

        let mut manifested = false;
        for _ in 0..100 {
            let in_play = state.objects.get(painter).zone == Zone::Battlefield;
            let action = match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { player, .. }
                    if player == me && state.stack.is_empty() && in_play =>
                {
                    manifested = true;
                    break;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(painter)) =>
                {
                    Action::ChooseEffectTarget(Target::Object(painter))
                }
                other => panic!("unexpected decision: {other:?}"),
            };
            act(&mut state, action);
        }
        assert!(manifested, "{me:?}");
        assert!(state.objects.get(painter).v4.face_down_v1.is_some());

        state.players[me.index()].mana_pool[C.pool_index()] = 2;
        act(&mut state, Action::ActivateAbility(painter, 255));
        asks_nothing(&mut state, "turned face up");
        assert!(state.objects.get(painter).v4.face_down_v1.is_none());
        assert_eq!(chosen(&state, me), (0, 1));
        each_export(&state, &lists, None, |mut game, _, at| {
            asks_nothing(&mut game, at);
            assert_eq!(chosen(&game, me), (0, 1), "{me:?}, {at}");
        });
    }
}
