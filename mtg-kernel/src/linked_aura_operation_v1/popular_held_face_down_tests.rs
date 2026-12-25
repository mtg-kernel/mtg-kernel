//! A face-down permanent pays a cost inside an operation that can stop at a
//! question (#1622). A save at that question is loaded by running the operation
//! again and comparing the two worlds, so the question's world must be the one
//! an earlier version saved: without the mark that the permanent was face down.
//! The spell or ability, and each trigger that will copy that spell, are marked
//! when the operation is over.
//!
//! The question is the choice between two exile effects, Dauthi Voidwalker's and
//! Sanctifier en-Vec's, for a black permanent.
use super::*;
use crate::card_def::{card_id_by_name, CARD_DEFS};
use crate::effect::EffectOp;
use crate::engine::{
    advance_until_decision, issue_and_step_for_test, mark_held_payments, step, CastMode,
    HeldFaceDownPaymentsV1, UnsupportedMechanic,
};
use crate::ids::{ObjectId, StackItemId};
use crate::mana::ManaColor;
use crate::state::{
    FaceDownPaidV1, FaceDownV1, GameObject, ObjectStateV4, PaidCharacteristicsV1, PaidCostRefV4,
    PaidPermanentV1, StackItem, Step,
};
use crate::step_bound_v1::with_bound_v1;
use crate::trigger::PendingTrigger;
use serde_json::Value;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const BOTH: [&str; 2] = ["Dauthi Voidwalker", "Sanctifier en-Vec"];
const CHANDRA: &str = "Chandra, Hope's Beacon";
const BARGAIN: &str = "Reckoner's Bargain";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// `player`'s first main phase. Both libraries are Islands.
fn world(player: PlayerId) -> GameState {
    let islands = [id("Island"); 30];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &islands,
        &islands,
        crate::rl::card_name,
        0x1622,
        player,
    );
    state.step = Step::Main1;
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[usize::from(card_def)].object_name.into(),
        owner: player,
        controller: player,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    let seat = &mut state.players[player.index()];
    match zone {
        Zone::Hand => seat.hand.push(object),
        Zone::Battlefield => seat.battlefield.push(object),
        Zone::Graveyard => seat.graveyard.push(object),
        _ => panic!("helper zone"),
    }
    object
}

/// Chandra enters, so she has her loyalty.
fn chandra(state: &mut GameState, player: PlayerId) {
    let card = put(state, player, CHANDRA, Zone::Hand);
    let entry = ProposedEvent::zone_change(card, Zone::Battlefield);
    crate::event::propose_and_commit(state, entry);
    assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
}

fn float(state: &mut GameState, player: PlayerId, mana: &[(ManaColor, u8)]) {
    let pool = &mut state.players[player.index()].mana_pool;
    for (color, amount) in mana {
        pool[color.pool_index()] = *amount;
    }
}

fn act(state: &mut GameState, action: Action) {
    issue_and_step_for_test(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

fn text(state: &GameState) -> String {
    serde_json::to_string(state).unwrap()
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_str(&text(state)).unwrap()
}

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}

/// Answers what has only one sensible answer until nothing waits any more.
fn settle(state: &mut GameState) {
    for _ in 0..200 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            // Reckoner's Bargain is black too, and is exiled as it leaves.
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            other => panic!("unexpected decision: {other:?}"),
        };
        act(state, action);
    }
    panic!("something always waits");
}

/// `player` casts `card` on `aim`, face down if `mode` says so, and it resolves.
fn cast(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    mana: &[(ManaColor, u8)],
    mode: CastMode,
    aim: Option<ObjectId>,
) -> ObjectId {
    let card = put(state, player, name, Zone::Hand);
    float(state, player, mana);
    act(state, Action::CastSpell(card));
    loop {
        let action = match advance_until_decision(state) {
            Decision::ChooseCastMode { .. } => Action::ChooseCastMode(mode),
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = Target::Object(aim.unwrap());
                assert!(legal_targets.contains(&target));
                Action::ChooseTarget(target)
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("{name}: {other:?}"),
        };
        act(state, action);
    }
    settle(state);
    assert_eq!(state.objects.get(card).zone, Zone::Battlefield, "{name}");
    card
}

/// How the active player pays with a face-down Nantuko Vigilante.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Play {
    /// Reckoner's Bargain. No question.
    Bargain,
    /// Reckoner's Bargain, while Painter's Servant makes everything black and
    /// the Vigilante has an Essence Flare. The first question is about the
    /// Vigilante, in the middle of the payment. The second one is about the
    /// Aura, once the spell is on the stack.
    BargainAndFlare,
    /// The same without the Aura. The only question is about the Vigilante.
    BlackBargain,
    /// Curie exiles the Vigilante, which is an artifact because of Unable to
    /// Scream. Painter's Servant makes that Aura black. The only question is
    /// about the Aura, after the ability is on the stack.
    Curie,
}

const ASKS: [Play; 3] = [Play::BargainAndFlare, Play::BlackBargain, Play::Curie];

impl Play {
    fn questions(self) -> usize {
        match self {
            Self::Bargain => 0,
            Self::BlackBargain | Self::Curie => 1,
            Self::BargainAndFlare => 2,
        }
    }
}

struct Paid {
    /// Everything is chosen. The next advance pays.
    ready: GameState,
    vigilante: ObjectId,
}

/// `player` makes every choice for `play`. `others` are the opponent's
/// permanents.
fn payment(player: PlayerId, play: Play, others: &[&str], with_chandra: bool) -> Paid {
    let mut state = world(player);
    let opponent = player.opponent();
    let morph = [(ManaColor::C, 3)];
    let vigilante = cast(
        &mut state,
        player,
        "Nantuko Vigilante",
        &morph,
        CastMode::Alternative,
        None,
    );
    assert!(state.objects.get(vigilante).v4.face_down_v1.is_some());
    let aura = match play {
        Play::Bargain | Play::BlackBargain => None,
        Play::BargainAndFlare => Some("Essence Flare"),
        Play::Curie => Some("Unable to Scream"),
    };
    if let Some(aura) = aura {
        let blue = [(ManaColor::U, 1)];
        let aim = Some(vigilante);
        let aura = cast(&mut state, player, aura, &blue, CastMode::Normal, aim);
        assert!(state.objects.get(vigilante).attachments.contains(&aura));
    }
    if play != Play::Bargain {
        let painter = put(&mut state, opponent, "Painter's Servant", Zone::Battlefield);
        let painter = &mut state.objects.get_mut(painter).v4;
        painter.chosen_color = Some(ManaColor::B);
        painter.layer_timestamp = Some(1);
    }
    for name in others {
        put(&mut state, opponent, name, Zone::Battlefield);
    }
    if with_chandra {
        chandra(&mut state, player);
    }
    let first = if play == Play::Curie {
        float(&mut state, player, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        let curie = "Curie, Emergent Intelligence";
        let curie = put(&mut state, player, curie, Zone::Battlefield);
        put(&mut state, player, "Myr Enforcer", Zone::Battlefield);
        Action::ActivateAbility(curie, 0)
    } else {
        // A second creature, so the player has to choose.
        put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        float(&mut state, player, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        Action::CastSpell(put(&mut state, player, BARGAIN, Zone::Hand))
    };
    act(&mut state, first);
    let decision = advance_until_decision(&mut state);
    let Decision::ChooseCostTargets { candidates, .. } = decision else {
        panic!("{play:?}: {decision:?}");
    };
    assert!(candidates.contains(&vigilante), "{play:?}: {candidates:?}");
    act(&mut state, Action::ChooseCostTarget(vigilante));
    assert_eq!(state.objects.get(vigilante).zone, Zone::Battlefield);
    Paid {
        ready: state,
        vigilante,
    }
}

/// The stack item that `card` paid for.
fn paid_item(state: &GameState, card: ObjectId) -> StackItemId {
    let mut items = state
        .stack
        .iter()
        .filter(|item| !item.is_copy)
        .filter(|item| {
            item.v4
                .paid_cost_refs
                .iter()
                .any(|paid| paid.object == card)
        })
        .map(|item| item.v4.stack_item_id);
    let item = items.next().expect("the paid spell or ability");
    assert_eq!(items.next(), None);
    item
}

/// Whether each record of `item` in `value` is marked, wherever it is: on the
/// stack, in a trigger's snapshot, in a menu or in a world inside it.
fn marks(value: &Value, item: StackItemId) -> Vec<bool> {
    let mut found = Vec::new();
    match value {
        Value::Array(values) => {
            for value in values {
                found.extend(marks(value, item));
            }
        }
        Value::Object(fields) => {
            if fields.get("stack_item_id").and_then(Value::as_u64) == Some(item.0) {
                let records = fields.get("paid_cost_refs").and_then(Value::as_array);
                for record in records.into_iter().flatten() {
                    found.push(record.get("face_down_v1") == Some(&Value::Bool(true)));
                }
            }
            for value in fields.values() {
                found.extend(marks(value, item));
            }
        }
        _ => {}
    }
    found
}

fn state_marks(state: &GameState, item: StackItemId) -> Vec<bool> {
    marks(&serde_json::to_value(state).unwrap(), item)
}

/// The operation is over: the item and `copies` snapshots of it are marked.
fn check_marked(state: &GameState, item: StackItemId, copies: usize, what: &str) {
    assert_eq!(state_marks(state, item), vec![true; 1 + copies], "{what}");
}

/// `state` as an earlier version saved it. Modeled: that version had no mark,
/// so every payment record loses the field here, also in the worlds inside.
fn older_save(state: &GameState) -> String {
    fn strip(value: &mut Value) {
        match value {
            Value::Array(values) => values.iter_mut().for_each(strip),
            Value::Object(fields) => {
                if let Some(Value::Array(records)) = fields.get_mut("paid_cost_refs") {
                    for record in records {
                        record.as_object_mut().unwrap().remove("face_down_v1");
                    }
                }
                fields.values_mut().for_each(strip);
            }
            _ => {}
        }
    }
    let mut json = serde_json::to_value(state).unwrap();
    strip(&mut json);
    json.to_string()
}

/// The world of a question about one of `player`'s permanents: exactly what an
/// earlier version saves there. The save as it is asks the same question again.
/// The same save with the mark in it doesn't match the operation, so the
/// comparison is as strict as before. While the spell is still being paid for,
/// its row has no payment that could carry the mark.
fn check_question(state: &mut GameState, player: PlayerId, vigilante: ObjectId, what: &str) {
    let decision = advance_until_decision(state);
    assert!(
        matches!(
            decision,
            Decision::ChooseEffectOption { player: asked, option_count: 2, .. } if asked == player
        ),
        "{what}: {decision:?}"
    );
    assert!(has_pending(state) && !locally_owned(state), "{what}");
    let saved = serde_json::to_value(&*state).unwrap().to_string();
    assert_eq!(saved, older_save(state), "{what}");
    assert!(!saved.contains("held_face_down_payments"), "{what}");

    let again = advance_until_decision(&mut reload(state));
    assert_eq!(again, decision, "{what}");
    let mut marked = state.clone();
    let records = marked
        .stack
        .iter_mut()
        .flat_map(|item| &mut item.v4.paid_cost_refs)
        .filter(|paid| paid.object == vigilante);
    let mut changed = 0;
    for paid in records {
        paid.face_down_v1 = FaceDownPaidV1(true);
        changed += 1;
    }
    let paying = state.stack.iter().any(|item| {
        let origin = state.objects.get(item.source).v4.spell_cast_origin;
        origin.is_some_and(|origin| origin.finalized_method.is_none())
    });
    assert_eq!(changed == 0, paying, "{what}");
    if paying {
        return;
    }
    let decision = advance_until_decision(&mut reload(&marked));
    assert!(
        matches!(
            decision,
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                ..
            }
        ),
        "{what}: {decision:?}"
    );
}

/// How a question is answered.
#[derive(Debug, Clone, Copy)]
enum Route {
    /// In the running game.
    Live,
    /// In an older save, right after loading.
    Loaded,
    /// In an older save, after the driver asked again.
    LoadedAndAsked,
}

/// Both seats, each question and each answer, in the running game and in an
/// older save, with and without Chandra's trigger, which copies the spell. When
/// the operation is over, the payment is marked on the spell or ability and in
/// Chandra's snapshot. The Bargain gains no life. Neither does its copy, because
/// the payment it carries is marked too.
#[test]
fn issue1622_a_question_after_a_payment_keeps_an_older_saves_form() {
    for player in SEATS {
        for (play, chandra) in ASKS
            .into_iter()
            .flat_map(|play| [(play, false), (play, true)])
            .filter(|asked| *asked != (Play::Curie, true))
        {
            let Paid { ready, vigilante } = payment(player, play, &BOTH, chandra);
            for answers in 0..1u16 << play.questions() {
                let mut ends = Vec::new();
                for route in [Route::Live, Route::Loaded, Route::LoadedAndAsked] {
                    let what = format!("{player:?} {play:?} {chandra} {answers:b} {route:?}");
                    let mut game = ready.clone();
                    for question in 0..play.questions() {
                        check_question(&mut game, player, vigilante, &what);
                        if !matches!(route, Route::Live) {
                            game = serde_json::from_str(&older_save(&game)).unwrap();
                        }
                        if matches!(route, Route::LoadedAndAsked) {
                            check_question(&mut game, player, vigilante, &what);
                        }
                        let answer = Action::ChooseEffectOption((answers >> question) & 1);
                        step(&mut game, answer).unwrap_or_else(|e| panic!("{what}: {e}"));
                    }
                    let decision = advance_until_decision(&mut game);
                    assert!(
                        matches!(decision, Decision::CastSpellOrPass { .. }),
                        "{what}: {decision:?}"
                    );
                    let item = paid_item(&game, vigilante);
                    check_marked(&game, item, usize::from(chandra), &what);
                    ends.push(text(&game));

                    let mut later = reload(&game);
                    assert_eq!(text(&later), text(&game), "{what}");
                    assert_eq!(later.state_hash(), game.state_hash(), "{what}");
                    if play != Play::Curie {
                        let before = life(&later, player);
                        settle(&mut later);
                        assert_eq!(life(&later, player), before, "{what}");
                    }
                }
                assert!(
                    ends.iter().all(|end| *end == ends[0]),
                    "{player:?} {play:?}"
                );
            }
        }
    }
}

/// Without Sanctifier nobody is asked and no operation is replayed. The same
/// payments leave the same marks.
#[test]
fn issue1622_the_same_payment_without_a_question_leaves_the_same_marks() {
    for player in SEATS {
        for (play, chandra) in ASKS
            .into_iter()
            .flat_map(|play| [(play, false), (play, true)])
        {
            let what = format!("{player:?} {play:?} {chandra}");
            let paid = payment(player, play, &BOTH[..1], chandra);
            assert!(!potential_operation(&paid.ready), "{what}");
            let mut game = paid.ready;
            let decision = advance_until_decision(&mut game);
            assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
            let item = paid_item(&game, paid.vigilante);
            let copies = usize::from(chandra && play != Play::Curie);
            check_marked(&game, item, copies, &what);
        }
    }
}

/// Chandra's trigger and another one of the same player have to be put in an
/// order. The advance that pays ends with that menu, which holds her snapshot.
/// It must be the menu that the next advance gives.
#[test]
fn issue1622_a_menu_that_ends_the_operation_shows_the_marked_copy() {
    for player in SEATS {
        let mut paid = payment(player, Play::Bargain, &BOTH, true);
        put(&mut paid.ready, player, "Guttersnipe", Zone::Battlefield);
        assert!(potential_operation(&paid.ready));
        let mut game = paid.ready;
        let menu = advance_until_decision(&mut game);
        let item = paid_item(&game, paid.vigilante);
        let Decision::OrderTriggers { pending, .. } = &menu else {
            panic!("{player:?}: {menu:?}");
        };
        assert_eq!(pending.len(), 2);
        let pending = serde_json::to_value(pending).unwrap();
        assert_eq!(marks(&pending, item), [true], "{player:?}");
        check_marked(&game, item, 1, "ordering");

        let mut loaded = reload(&game);
        for game in [&mut game, &mut loaded] {
            assert_eq!(advance_until_decision(game), menu);
            let before = life(game, player);
            settle(game);
            assert_eq!(life(game, player), before, "{player:?}");
        }
    }
}

/// Two legendary lands with one name are there as the spell is paid for, put in
/// by the test. Chandra's trigger waits behind that choice, with the mark.
#[test]
fn issue1622_a_copy_that_waits_behind_the_legend_rule_is_marked() {
    for player in SEATS {
        let mut paid = payment(player, Play::Bargain, &BOTH, true);
        let lands = [0, 1].map(|_| put(&mut paid.ready, player, "Karakas", Zone::Battlefield));
        let mut game = paid.ready;
        let decision = advance_until_decision(&mut game);
        let Decision::ChooseLegendPermanent { candidates, .. } = decision else {
            panic!("{player:?}: {decision:?}");
        };
        assert_eq!(candidates, lands);
        assert!(game.pending_legend_rule_v1.is_some());
        let item = paid_item(&game, paid.vigilante);
        check_marked(&game, item, 1, "behind the legend rule");
        for mut game in [reload(&game), game] {
            act(&mut game, Action::ChooseLegendPermanent(lands[0]));
            let _ = advance_until_decision(&mut game);
            check_marked(&game, item, 1, "after the legend rule");
            let before = life(&game, player);
            settle(&mut game);
            assert_eq!(life(&game, player), before, "{player:?}");
        }
    }
}

/// The original is countered before Chandra's trigger resolves. The copy is made
/// from her snapshot, which must be a valid one on its own, and draws two cards.
/// It carries the payment, live and loaded: it gains no life for a creature that
/// was face down, and the printed mana value for the same creature face up.
#[test]
fn issue1622_the_copy_of_a_countered_original_gains_nothing() {
    let printed = CARD_DEFS[usize::from(id("Nantuko Vigilante"))].mana_value;
    assert!(printed > 0);
    for (player, face_down) in SEATS
        .into_iter()
        .flat_map(|seat| [(seat, true), (seat, false)])
    {
        let other = player.opponent();
        let (mut game, vigilante) = if face_down {
            let paid = payment(player, Play::Bargain, &BOTH, true);
            (paid.ready, paid.vigilante)
        } else {
            // The same choices as in `payment`, with the creature cast face up.
            let mut game = world(player);
            let mana = [(ManaColor::G, 1), (ManaColor::C, 3)];
            let name = "Nantuko Vigilante";
            let vigilante = cast(&mut game, player, name, &mana, CastMode::Normal, None);
            assert!(game.objects.get(vigilante).v4.face_down_v1.is_none());
            for name in BOTH {
                put(&mut game, other, name, Zone::Battlefield);
            }
            chandra(&mut game, player);
            put(&mut game, player, "Llanowar Elves", Zone::Battlefield);
            float(&mut game, player, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
            let spell = put(&mut game, player, BARGAIN, Zone::Hand);
            act(&mut game, Action::CastSpell(spell));
            let _ = advance_until_decision(&mut game);
            act(&mut game, Action::ChooseCostTarget(vigilante));
            (game, vigilante)
        };
        let gained = if face_down { 0 } else { i32::from(printed) };
        let counterspell = put(&mut game, other, "Counterspell", Zone::Hand);
        float(&mut game, other, &[(ManaColor::U, 2)]);
        let _ = advance_until_decision(&mut game);
        let item = paid_item(&game, vigilante);
        // The original and Chandra's snapshot of it.
        assert_eq!(state_marks(&game, item), [face_down; 2], "{player:?}");
        let bargain = game
            .stack
            .iter()
            .find(|row| row.v4.stack_item_id == item)
            .unwrap()
            .source;
        for mut game in [reload(&game), game] {
            let before = (life(&game, player), game.players[player.index()].hand.len());
            act(&mut game, Action::Pass);
            let decision = advance_until_decision(&mut game);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { player, .. } if player == other),
                "{decision:?}"
            );
            act(&mut game, Action::CastSpell(counterspell));
            let target = Target::Object(bargain);
            let decision = advance_until_decision(&mut game);
            assert!(
                matches!(&decision, Decision::ChooseTargets { legal_targets, .. }
                    if legal_targets.contains(&target)),
                "{decision:?}"
            );
            act(&mut game, Action::ChooseTarget(target));
            settle(&mut game);
            assert_eq!(game.objects.get(bargain).zone, Zone::Exile);
            let after = (life(&game, player), game.players[player.index()].hand.len());
            let expected = (before.0 + gained, before.1 + 2);
            assert_eq!(after, expected, "{player:?}, face down: {face_down}");
        }
    }
}

/// The opponent's own Reckoner's Bargain and Chandra's copy of it wait already,
/// paid with a face-up creature. Both records stay as they are. The spell and its
/// copy count the same payment (707.10), so each gains the printed mana value.
#[test]
fn issue1622_another_spell_and_its_waiting_copy_stay_as_they_are() {
    for player in SEATS {
        let other = player.opponent();
        let mut game = world(player);
        let vigilante = cast(
            &mut game,
            player,
            "Nantuko Vigilante",
            &[(ManaColor::C, 3)],
            CastMode::Alternative,
            None,
        );
        put(&mut game, player, "Llanowar Elves", Zone::Battlefield);
        for name in BOTH {
            put(&mut game, other, name, Zone::Battlefield);
        }
        let elves = put(&mut game, other, "Llanowar Elves", Zone::Battlefield);
        let mut items = Vec::new();
        for (seat, creature) in [(other, elves), (player, vigilante)] {
            chandra(&mut game, seat);
            let spell = put(&mut game, seat, BARGAIN, Zone::Hand);
            float(&mut game, seat, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
            // The other player passes first.
            act(&mut game, Action::Pass);
            let decision = advance_until_decision(&mut game);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { player, .. } if player == seat),
                "{decision:?}"
            );
            act(&mut game, Action::CastSpell(spell));
            let _ = advance_until_decision(&mut game);
            act(&mut game, Action::ChooseCostTarget(creature));
            let _ = advance_until_decision(&mut game);
            items.push(paid_item(&game, creature));
        }
        assert_eq!(state_marks(&game, items[0]), [false, false], "{player:?}");
        check_marked(&game, items[1], 1, "the player's own");
        let printed = CARD_DEFS[usize::from(id("Llanowar Elves"))].mana_value;
        assert!(printed > 0);
        let before = SEATS.map(|seat| life(&game, seat));
        settle(&mut game);
        let gained = |seat: PlayerId| life(&game, seat) - before[seat.index()];
        // Once for the spell and once for Chandra's copy.
        assert_eq!(gained(other), 2 * i32::from(printed), "{player:?}");
        assert_eq!(gained(player), 0, "{player:?}");
    }
}

/// An operation can end a game with a halt and still report no error. That game
/// keeps the world it halted in, live and loaded, with an unmarked payment. The
/// same payment without the halt is marked.
///
/// The halt is modeled. The Vigilante, or the Aura that was on it, is the fourth
/// card type in the graveyard, so Dragon's Rage Channeler gets +2/+2. The counters
/// put on it by hand leave no room for that, and the state check after the payment
/// refuses its size.
#[test]
fn issue1622_a_halted_operation_marks_nothing() {
    for player in SEATS {
        for play in [Play::Bargain, Play::Curie] {
            let paid = payment(player, play, &[], false);
            for halts in [false, true] {
                let what = format!("{player:?} {play:?} {halts}");
                let mut game = paid.ready.clone();
                for name in ["Island", "Lightning Bolt", "Mox Opal"] {
                    put(&mut game, player, name, Zone::Graveyard);
                }
                let channeler = "Dragon's Rage Channeler";
                let channeler = put(&mut game, player, channeler, Zone::Battlefield);
                if halts {
                    // Its own power and toughness are 1.
                    let counters = &mut game.objects.get_mut(channeler).counters;
                    counters.plus1_plus1 = i32::MAX - 1;
                }
                for game in [reload(&game), game] {
                    assert_eq!(game.engine.halted, None, "{what}");
                    let replayed = replay_live_v1(&game, &OperationV1::Advance).replayed;
                    let (ended, _) = replayed.unwrap();
                    assert!(!locally_owned(&ended), "{what}");
                    let refused = (UnsupportedMechanic::InvalidEffectContinuation, channeler);
                    assert_eq!(ended.engine.halted, halts.then_some(refused), "{what}");
                    let item = paid_item(&ended, paid.vigilante);
                    assert_eq!(state_marks(&ended, item), [!halts], "{what}");
                }
            }
        }
    }
}

/// The step limit ends the operation at every possible point, live and loaded. A
/// game that ends there keeps its runner. Neither that runner nor the world has
/// the mark.
#[test]
fn issue1622_the_step_limit_leaves_no_mark_and_nothing_held() {
    for player in SEATS {
        let paid = payment(player, Play::Bargain, &BOTH, true);
        assert!(potential_operation(&paid.ready));
        let mut whole = paid.ready.clone();
        let _ = advance_until_decision(&mut whole);
        let item = paid_item(&whole, paid.vigilante);
        for loaded in [false, true] {
            let (mut with_runner, mut after_the_payment) = (0, 0);
            for bound in 0.. {
                assert!(bound < 100_000, "the payment never fits");
                let mut game = if loaded {
                    reload(&paid.ready)
                } else {
                    paid.ready.clone()
                };
                let decision = with_bound_v1(bound, || advance_until_decision(&mut game));
                let Decision::Halted { mechanic, .. } = decision else {
                    check_marked(&game, item, 1, "the limit isn't reached");
                    break;
                };
                assert_eq!(mechanic, UnsupportedMechanic::StepBoundExceeded);
                let marks = state_marks(&game, item);
                assert!(!marks.contains(&true), "{player:?} {loaded} {bound}");
                after_the_payment += usize::from(!marks.is_empty());
                if let Some(runner) = &game.engine.linked_aura_operation_v1.runtime {
                    assert!(runner.held_face_down_payments.is_empty(), "{bound}");
                    with_runner += 1;
                }
            }
            assert!(after_the_payment > 0, "{player:?} {loaded}");
            assert!(with_runner > 0, "{player:?} {loaded}");
        }
    }
}

/// A face-down Head of the Hunt makes the driver run the payment as such an
/// operation. Its controller may look at it, the other player may not (708.5).
/// Another face-down card doesn't start one. Both games end the same way at every
/// step limit, and otherwise in the same world but for that card.
#[test]
fn issue1622_a_hidden_card_that_starts_an_operation_changes_nothing() {
    for player in SEATS {
        let other = player.opponent();
        let games = ["Head of the Hunt", "Llanowar Elves"].map(|name| {
            let mut paid = payment(player, Play::Bargain, &[], true);
            let hidden = put(&mut paid.ready, other, name, Zone::Battlefield);
            let card = paid.ready.objects.get_mut(hidden);
            card.name = "hidden".into();
            card.v4.face_down_v1 = Some(FaceDownV1 {
                disguised: false,
                lookers: 1 << other.index(),
                hidden_by: None,
                hidden_by_source: None,
            });
            assert_eq!(potential_operation(&paid.ready), name != "Llanowar Elves");
            (paid, hidden)
        });
        let ends = |bound: Option<u64>| {
            games.each_ref().map(|(paid, _)| {
                let mut game = paid.ready.clone();
                let decision = match bound {
                    Some(bound) => with_bound_v1(bound, || advance_until_decision(&mut game)),
                    None => advance_until_decision(&mut game),
                };
                (game, decision)
            })
        };
        let [(mut head, menu), (elves, other_menu)] = ends(None);
        assert_eq!(menu, other_menu);
        assert!(matches!(menu, Decision::CastSpellOrPass { .. }));
        let item = paid_item(&head, games[0].0.vigilante);
        check_marked(&head, item, 1, "a hidden Head of the Hunt");
        let (_, hidden) = games[0];
        assert_eq!(hidden, games[1].1);
        *head.objects.get_mut(hidden) = elves.objects.get(hidden).clone();
        assert_eq!(text(&head), text(&elves), "{player:?}");

        let limited = |decision: &Decision| {
            matches!(
                decision,
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    ..
                }
            )
        };
        for bound in 0.. {
            assert!(bound < 100_000, "the payment never fits");
            let [(_, head), (_, elves)] = ends(Some(bound));
            assert_eq!(limited(&head), limited(&elves), "{player:?} {bound}");
            if !limited(&head) {
                assert_eq!(head, elves);
                break;
            }
        }
    }
}

/// A trigger that waits to be put on the stack.
fn waiting(controller: PlayerId, source: ObjectId, effect: EffectOp) -> PendingTrigger {
    PendingTrigger {
        controller,
        source,
        granted_by: None,
        effect,
        is_madness_offer: false,
        kicked: false,
        target_spec: crate::card_def::TargetSpec::None,
        targets: Vec::new(),
        target_contracts: Vec::new(),
        placement_ordered: false,
        source_contract: None,
        optional_additional_cost_paid: None,
        paid_cost_refs: Vec::new(),
    }
}

/// `player`'s paid Bargain waits, and an operation runs that holds its mark
/// back: the game, the Bargain's stack id, and what the operation holds.
fn held(player: PlayerId) -> (GameState, StackItemId, Vec<HeldFaceDownPaymentsV1>) {
    let paid = payment(player, Play::Bargain, &[], false);
    let mut state = paid.ready;
    let _ = advance_until_decision(&mut state);
    let item = paid_item(&state, paid.vigilante);
    check_marked(&state, item, 0, "no operation");
    state.engine.linked_aura_operation_v1.runtime =
        Some(Box::new(runner_serde_tests::runner(true)));
    let mut records: Vec<PaidCostRefV4> = state.stack.last().unwrap().v4.paid_cost_refs.clone();
    HeldFaceDownPaymentsV1::hold(&mut state, item, &mut records);
    assert!(records[0].face_down_v1.is_empty());
    state.stack.last_mut().unwrap().v4.paid_cost_refs = records;
    let runner = state.engine.linked_aura_operation_v1.runtime.as_ref();
    let held = runner.unwrap().held_face_down_payments.clone();
    assert_eq!(held.len(), 1);
    (state, item, held)
}

/// A journal's copy of the running operation has nothing that is held back. It
/// is the same before and after saving and loading, and the same as without the
/// payment. The operation itself still holds it.
#[test]
fn issue1622_a_borrowed_runner_holds_nothing() {
    for player in SEATS {
        let (state, ..) = held(player);
        let mut without = state.clone();
        let runner = without.engine.linked_aura_operation_v1.runtime.as_mut();
        runner.unwrap().held_face_down_payments.clear();

        let panda = capture_panda_replay_borrow_v1(&without);
        let borrowed = capture_panda_replay_borrow_v1(&state);
        assert_eq!(borrowed, panda);
        let bytes = serde_json::to_vec(&borrowed).unwrap();
        assert_eq!(bytes, serde_json::to_vec(&panda).unwrap());
        let restored: PandaReplayBorrowV1 = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, borrowed);

        let end_turn = capture_end_turn_replay_borrow_v1(&without);
        let borrowed = capture_end_turn_replay_borrow_v1(&state);
        assert_eq!(borrowed, end_turn);
        let bytes = serde_json::to_vec(&borrowed).unwrap();
        assert_eq!(bytes, serde_json::to_vec(&end_turn).unwrap());
        let restored: EndTurnReplayBorrowV1 = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, borrowed);

        let runner = state.engine.linked_aura_operation_v1.runtime.as_ref();
        assert_eq!(runner.unwrap().held_face_down_payments.len(), 1);
    }
}

/// What a payment says of a face-up permanent is held back in the same way. It
/// comes back as it was, on the spell and in a snapshot of it, and doesn't turn
/// into the face-down mark.
#[test]
fn issue1622_what_a_face_up_permanent_was_is_held_back_too() {
    for player in SEATS {
        let paid = payment(player, Play::Bargain, &[], false);
        let mut state = paid.ready;
        let _ = advance_until_decision(&mut state);
        let item = paid_item(&state, paid.vigilante);
        let was = PaidPermanentV1(Some(PaidCharacteristicsV1 {
            mana_value: 5,
            artifact: true,
        }));
        let mut records = state.stack.last().unwrap().v4.paid_cost_refs.clone();
        records[0].face_down_v1 = FaceDownPaidV1::default();
        records[0].permanent_v1 = was;
        let wanted = records.clone();
        state.engine.linked_aura_operation_v1.runtime =
            Some(Box::new(runner_serde_tests::runner(true)));
        HeldFaceDownPaymentsV1::hold(&mut state, item, &mut records);
        assert!(records[0].permanent_v1.is_empty());
        assert!(records[0].face_down_v1.is_empty());
        state.stack.last_mut().unwrap().v4.paid_cost_refs = records;
        let runner = state.engine.linked_aura_operation_v1.runtime.take();
        let held = runner.unwrap().held_face_down_payments;

        let spell = Box::new(state.stack.last().unwrap().clone());
        let source = spell.source;
        let effect = EffectOp::CopySpellSnapshot { spell };
        state.engine.pending_triggers = vec![waiting(player, source, effect)];
        mark_held_payments(&mut state, &held, None);
        assert_eq!(state.stack.last().unwrap().v4.paid_cost_refs, wanted);
        let EffectOp::CopySpellSnapshot { spell } = &state.engine.pending_triggers[0].effect else {
            unreachable!()
        };
        assert_eq!(spell.v4.paid_cost_refs, wanted);
    }
}

/// Snapshots of the paid spell are marked wherever a trigger can wait, one by
/// one and several in one trigger. A snapshot with another stack id is another
/// cast, even of the same card with the same payment, and stays as it is. If the
/// spell itself is gone, only the snapshots are marked. If those are gone too,
/// nothing happens.
#[test]
fn issue1622_only_the_same_cast_is_marked() {
    for player in SEATS {
        let (mut state, item, held) = held(player);
        state.engine.linked_aura_operation_v1.runtime = None;
        let own: StackItem = state.stack.last().unwrap().clone();
        let mut another = own.clone();
        another.v4.stack_item_id = StackItemId(item.0 + 1_000);
        let copy = |spell: &StackItem| EffectOp::CopySpellSnapshot {
            spell: Box::new(spell.clone()),
        };
        let trigger = |effect| waiting(player, own.source, effect);

        let bare = {
            let mut bare = state.clone();
            bare.stack.clear();
            bare
        };
        let mut nothing = bare.clone();
        mark_held_payments(&mut nothing, &held, None);
        assert_eq!(text(&nothing), text(&bare), "{player:?}");

        let mut placed = own.clone();
        placed.kind = crate::state::StackItemKind::TriggeredAbility;
        placed.v4.stack_item_id = StackItemId(item.0 + 2_000);
        placed.v4.paid_cost_refs = Vec::new();
        placed.inline_effect = Some(copy(&own));
        for spell_is_there in [true, false] {
            let mut game = state.clone();
            if !spell_is_there {
                game.stack.pop();
            }
            game.stack.push(placed.clone());
            game.engine.pending_triggers = vec![
                trigger(copy(&own)),
                trigger(copy(&another)),
                trigger(EffectOp::Sequence(vec![copy(&own), copy(&own)])),
            ];
            game.legend_pending_v1 = Some(vec![trigger(copy(&own))]);
            game.wildwood_waiting_v1 = Some(vec![trigger(copy(&own))]);
            game.raid_waiting_v1 = Some(vec![trigger(copy(&own))]);
            let mut menu = Decision::OrderTriggers {
                player,
                pending: game.engine.pending_triggers.clone(),
            };
            mark_held_payments(&mut game, &held, Some(&mut menu));
            let expected = vec![true; 7 + usize::from(spell_is_there)];
            assert_eq!(state_marks(&game, item), expected, "{player:?}");
            let other = another.v4.stack_item_id;
            assert_eq!(state_marks(&game, other), [false], "{player:?}");
            let Decision::OrderTriggers { pending, .. } = menu else {
                unreachable!()
            };
            assert_eq!(pending, game.engine.pending_triggers, "{player:?}");
        }
    }
}
