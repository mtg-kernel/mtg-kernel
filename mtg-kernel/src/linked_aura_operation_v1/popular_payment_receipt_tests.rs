//! A question in the middle of a spell's payment comes after the cast left
//! `pending_cast` and before its receipt is written. A game saved there has to
//! load (#1837): the operation's original world still holds the cast.
//!
//! The question is the choice between two exile effects, Dauthi Voidwalker's and
//! Sanctifier en-Vec's, for the creature that Reckoner's Bargain sacrifices.
//! Painter's Servant makes that creature black. If it had an Aura, the same
//! question follows for the Aura, once the spell has its receipt.
use super::*;
use crate::engine::{advance_until_decision, step, UnsupportedMechanic};
use crate::ids::ObjectId;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::state::Step;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const LOST: &str = "published spell lost its cast identity receipt";

struct Payment {
    /// Everything is chosen. The next advance pays.
    ready: GameState,
    player: PlayerId,
    bargain: ObjectId,
    elves: ObjectId,
    /// Essence Flare on the Elves.
    aura: Option<ObjectId>,
}

impl Payment {
    fn questions(&self) -> usize {
        1 + usize::from(self.aura.is_some())
    }
}

fn act(state: &mut GameState, action: Action) {
    let decision = advance_until_decision(state);
    step(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?} at {decision:?}: {error}"));
}

fn float(state: &mut GameState, player: PlayerId, mana: &[(ManaColor, u8)]) {
    for (color, amount) in mana {
        state.players[player.index()].mana_pool[color.pool_index()] = *amount;
    }
}

/// Passes until the stack is empty. Reckoner's Bargain is black too, so leaving
/// the stack asks once more. The first effect is taken.
fn settle(state: &mut GameState) {
    for _ in 0..20 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            other => panic!("unexpected decision: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the stack never emptied");
}

/// `player` casts Reckoner's Bargain and chooses the Elves as its cost.
fn payment(player: PlayerId, with_aura: bool) -> Payment {
    let island = crate::card_def::card_id_by_name("Island").unwrap();
    let library = [island; 10];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &library,
        &library,
        crate::rl::card_name,
        0x1837,
        player,
    );
    state.step = Step::Main1;
    let opponent = player.opponent();
    let elves = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
    // A second creature, so the player has to choose.
    put(&mut state, player, "Birds of Paradise", Zone::Battlefield);
    let aura = with_aura.then(|| {
        let aura = put(&mut state, player, "Essence Flare", Zone::Hand);
        float(&mut state, player, &[(ManaColor::U, 1)]);
        act(&mut state, Action::CastSpell(aura));
        act(&mut state, Action::ChooseTarget(Target::Object(elves)));
        settle(&mut state);
        assert_eq!(state.objects.get(elves).attachments, [aura]);
        aura
    });
    let painter = put(&mut state, opponent, "Painter's Servant", Zone::Battlefield);
    let painter = &mut state.objects.get_mut(painter).v4;
    painter.chosen_color = Some(ManaColor::B);
    painter.layer_timestamp = Some(1);
    for name in ["Dauthi Voidwalker", "Sanctifier en-Vec"] {
        put(&mut state, opponent, name, Zone::Battlefield);
    }
    let bargain = put(&mut state, player, "Reckoner's Bargain", Zone::Hand);
    float(&mut state, player, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    act(&mut state, Action::CastSpell(bargain));
    act(&mut state, Action::ChooseCostTarget(elves));
    assert_eq!(state.objects.get(elves).zone, Zone::Battlefield);
    Payment {
        ready: state,
        player,
        bargain,
        elves,
        aura,
    }
}

fn text(state: &GameState) -> String {
    serde_json::to_string(state).unwrap()
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_str(&text(state)).unwrap()
}

fn receipt_at(state: &GameState, spell: ObjectId) -> Option<usize> {
    state.engine.event_history.iter().position(|event| {
        matches!(event,
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == spell
        )
    })
}

/// Advances to question number `question` and checks where the cast is then. In
/// both the original world has it pending. Only the first one has the original's
/// row and no receipt yet.
fn ask(state: &mut GameState, paid: &Payment, question: usize) -> Decision {
    let decision = advance_until_decision(state);
    assert!(
        matches!(
            decision,
            Decision::ChooseEffectOption { player, option_count: 2, .. } if player == paid.player
        ),
        "{decision:?}"
    );
    let row = |state: &GameState| {
        let row = state.stack.iter().find(|item| item.source == paid.bargain);
        row.cloned().unwrap()
    };
    let (original, _) = pending_original_operation(state).unwrap();
    let cast = original.engine.pending_cast.as_ref().unwrap();
    assert_eq!(cast.spell, paid.bargain);
    assert!(state.engine.pending_cast.is_none());
    assert_eq!(receipt_at(state, paid.bargain).is_some(), question == 1);
    assert_eq!(row(state) == row(original), question == 0);
    decision
}

/// Both seats, with and without the Aura, and every answer. Each question is
/// answered in the running game, right after loading, and after the loaded game
/// asked again. All three write the same save after the payment and at the end.
#[test]
fn issue1837_a_bargain_goes_on_from_a_save_at_each_question() {
    for (player, with_aura) in SEATS
        .into_iter()
        .flat_map(|seat| [(seat, false), (seat, true)])
    {
        let paid = payment(player, with_aura);
        for answers in 0..1u16 << paid.questions() {
            let mut ends = Vec::new();
            for route in ["running", "loaded", "loaded and asked again"] {
                let what = format!("{player:?} {with_aura} {answers:b} {route}");
                let mut game = paid.ready.clone();
                for question in 0..paid.questions() {
                    let decision = ask(&mut game, &paid, question);
                    if route != "running" {
                        game = reload(&game);
                    }
                    if route == "loaded and asked again" {
                        let saved = text(&game);
                        assert_eq!(ask(&mut game, &paid, question), decision, "{what}");
                        assert_eq!(text(&game), saved, "{what}");
                    }
                    let answer = Action::ChooseEffectOption((answers >> question) & 1);
                    step(&mut game, answer).unwrap_or_else(|error| panic!("{what}: {error}"));
                }
                let decision = advance_until_decision(&mut game);
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{what}: {decision:?}"
                );
                for (question, card) in [Some(paid.elves), paid.aura]
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    assert_eq!(game.objects.get(card).zone, Zone::Exile, "{what}");
                    assert_eq!(
                        crate::eternal_e9b_v1::has_void_counter(&game, card),
                        (answers >> question) & 1 == 1,
                        "{what}"
                    );
                }
                let paid_for = text(&game);
                settle(&mut game);
                // Two cards, and life equal to the Elves' mana value.
                assert_eq!(game.players[player.index()].hand.len(), 2, "{what}");
                assert_eq!(game.players[player.index()].life, 21, "{what}");
                ends.push((paid_for, text(&game)));
            }
            assert!(
                ends.iter().all(|end| *end == ends[0]),
                "{player:?} {with_aura} {answers:b}"
            );
        }
    }
}

/// The loaded game halts, and the answer is refused, with `reason` if it is known.
/// The refused game stays as it was.
fn check_refused(state: &GameState, reason: Option<&str>, what: &str) {
    let decision = advance_until_decision(&mut reload(state));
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
    let mut loaded = reload(state);
    let error = step(&mut loaded, Action::ChooseEffectOption(0)).unwrap_err();
    assert!(
        reason.is_none_or(|reason| error.contains(reason)),
        "{what}: {error}"
    );
    assert_eq!(text(&loaded), text(state), "{what}");
}

/// The unaltered save loads at both questions and goes on. Changed in one place
/// it doesn't. At the second question the row is the finished one, so the receipt
/// has to be there, although the original world has the cast pending as before.
#[test]
fn issue1837_a_changed_save_of_a_bargain_is_still_refused() {
    type Edit = fn(&mut GameState, &mut GameState);
    let edits: [(&str, Option<&str>, Edit); 4] = [
        ("a kicked row", Some(LOST), |game, _| {
            game.stack.last_mut().unwrap().kicked = true;
        }),
        ("another contract pending", Some(LOST), |_, original| {
            let cast = original.engine.pending_cast.as_mut().unwrap();
            cast.source_contract.controller = cast.controller.opponent();
        }),
        ("nothing pending", Some(LOST), |_, original| {
            original.engine.pending_cast = None;
        }),
        // The row is the pending cast's row. The operation's digest decides.
        ("another original world", None, |_, original| {
            original.players[0].life += 1;
        }),
    ];
    for player in SEATS {
        let paid = payment(player, true);
        let mut game = paid.ready.clone();
        let asked = ask(&mut game, &paid, 0);
        assert_eq!(ask(&mut reload(&game), &paid, 0), asked);
        for (what, reason, edit) in edits {
            let mut changed = game.clone();
            let owner = &mut changed.engine.linked_aura_operation_v1;
            let mut pending = owner.pending_meddling_mage_v1.take().unwrap();
            edit(&mut changed, &mut pending.original);
            let owner = &mut changed.engine.linked_aura_operation_v1;
            owner.pending_meddling_mage_v1 = Some(pending);
            assert_ne!(text(&changed), text(&game), "{what}");
            check_refused(&changed, reason, what);
        }

        let mut game = reload(&game);
        step(&mut game, Action::ChooseEffectOption(0)).unwrap();
        let asked = ask(&mut game, &paid, 1);
        let mut clean = reload(&game);
        assert_eq!(ask(&mut clean, &paid, 1), asked);
        step(&mut clean, Action::ChooseEffectOption(0)).unwrap();
        let at = receipt_at(&game, paid.bargain).unwrap();
        game.engine.event_history.remove(at);
        check_refused(&game, Some(LOST), "the second question without the receipt");
    }
}
