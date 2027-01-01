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
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::rl::{ObservationV5, PlayerSeatV1, TargetRefV1};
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

/// The loaded game halts, and the answer is refused because the receipt is
/// missing. The refused game stays as it was.
fn check_refused(state: &GameState, what: &str) {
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
    assert!(error.contains(LOST), "{what}: {error}");
    assert_eq!(text(&loaded), text(state), "{what}");
}

/// The unaltered save loads at both questions and goes on. Changed in one place
/// it doesn't. At the second question the row is the finished one, so the receipt
/// has to be there, although the original world has the cast pending as before.
#[test]
fn issue1837_a_changed_save_of_a_bargain_is_still_refused() {
    type Edit = fn(&mut GameState, &mut GameState);
    let edits: [(&str, Edit); 4] = [
        ("a kicked row", |game, _| {
            game.stack.last_mut().unwrap().kicked = true;
        }),
        ("another contract pending", |_, original| {
            let cast = original.engine.pending_cast.as_mut().unwrap();
            cast.source_contract.controller = cast.controller.opponent();
        }),
        ("nothing pending", |_, original| {
            original.engine.pending_cast = None;
        }),
        // The row is the pending cast's row. The operation's digest decides.
        ("another original world", |_, original| {
            original.players[0].life += 1;
        }),
    ];
    for player in SEATS {
        let paid = payment(player, true);
        let mut game = paid.ready.clone();
        let asked = ask(&mut game, &paid, 0);
        assert_eq!(ask(&mut reload(&game), &paid, 0), asked);
        for (what, edit) in edits {
            let mut changed = game.clone();
            let owner = &mut changed.engine.linked_aura_operation_v1;
            let mut pending = owner.pending_meddling_mage_v1.take().unwrap();
            edit(&mut changed, &mut pending.original);
            let owner = &mut changed.engine.linked_aura_operation_v1;
            owner.pending_meddling_mage_v1 = Some(pending);
            assert_ne!(text(&changed), text(&game), "{what}");
            check_refused(&changed, what);
        }

        let mut game = reload(&game);
        step(&mut game, Action::ChooseEffectOption(0)).unwrap();
        let asked = ask(&mut game, &paid, 1);
        let mut clean = reload(&game);
        assert_eq!(ask(&mut clean, &paid, 1), asked);
        step(&mut clean, Action::ChooseEffectOption(0)).unwrap();
        let at = receipt_at(&game, paid.bargain).unwrap();
        game.engine.event_history.remove(at);
        check_refused(&game, "the second question without the receipt");
    }
}

fn is_step_limit(decision: &Decision) -> bool {
    matches!(
        decision,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            ..
        }
    )
}

/// The step limit stops the replay behind this question for the running and the
/// loaded game alike, when it is asked again and when it is answered. A view may
/// show the spell only after a complete replay, so it stops there too.
#[test]
fn issue1837_the_step_limit_stops_a_loaded_bargain_like_a_running_one() {
    use crate::step_bound_v1::with_bound_v1;

    for player in SEATS {
        let paid = payment(player, false);
        let mut game = paid.ready.clone();
        let asked = ask(&mut game, &paid, 0);
        let answer = Action::ChooseEffectOption(1);
        let mut answered = game.clone();
        step(&mut answered, answer.clone()).unwrap();
        // What a view asks about the spell's row first.
        let shown = |state: &GameState| {
            let row = state.stack.iter().find(|item| item.source == paid.bargain);
            crate::engine::validated_stack_item_target_spec(row.unwrap(), state)
        };

        let [mut hidden, mut stopped] = [0; 2];
        let mut seen = false;
        for bound in 0.. {
            let what = format!("{player:?} {bound}");
            assert!(bound < 100_000, "{what}: the answer never fits");
            let [running, loaded] =
                [game.clone(), reload(&game)].map(|state| with_bound_v1(bound, || shown(&state)));
            assert_eq!(running.is_ok(), loaded.is_ok(), "{what}");
            if let Ok(spec) = running {
                assert_eq!(spec, None, "{what}");
                seen = true;
            } else {
                assert!(!seen, "{what}");
                hidden += 1;
            }

            let [running, loaded] = [game.clone(), reload(&game)]
                .map(|mut state| with_bound_v1(bound, || advance_until_decision(&mut state)));
            let asks = running == asked;
            assert!(asks || is_step_limit(&running), "{what}: {running:?}");
            assert_eq!(asks, loaded == asked, "{what}");
            assert!(asks || is_step_limit(&loaded), "{what}: {loaded:?}");
            assert!(seen || !asks, "{what}");

            let mut loaded = reload(&game);
            with_bound_v1(bound, || step(&mut loaded, answer.clone())).unwrap();
            let Some((mechanic, _)) = loaded.engine.halted.take() else {
                assert!(asks, "{what}");
                assert_eq!(text(&loaded), text(&answered), "{what}");
                break;
            };
            assert_eq!(mechanic, UnsupportedMechanic::StepBoundExceeded, "{what}");
            if !asks {
                // No answer, and nothing more was paid.
                assert_eq!(text(&loaded), text(&game), "{what}");
                stopped += 1;
            }
        }
        assert!(hidden > 0 && stopped > 0 && seen, "{player:?}");
    }
}

/// `player` pays for the flashback of Cabal Therapy with the Elves. The opponent
/// is its target and controls two Heads of the Hunt, so the payment asks which
/// one exiles them.
struct Therapy {
    game: GameState,
    opponent: PlayerId,
    therapy: ObjectId,
    elves: ObjectId,
}

fn therapy(player: PlayerId) -> Therapy {
    let opponent = player.opponent();
    let target = Target::Player(opponent);
    let mut game = ready_state_for(player);
    // For the views. The replay compares it, so it is set before the cast.
    crate::rl::enable_public_shroud_v1(&mut game);
    let elves = put(&mut game, player, "Llanowar Elves", Zone::Battlefield);
    // A second creature, so the player has to choose.
    put(&mut game, player, "Birds of Paradise", Zone::Battlefield);
    for _ in 0..2 {
        put(&mut game, opponent, "Head of the Hunt", Zone::Battlefield);
    }
    let therapy = put(&mut game, player, "Cabal Therapy", Zone::Graveyard);
    act(&mut game, Action::CastSpell(therapy));
    for _ in 0..4 {
        let action = match advance_until_decision(&mut game) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target));
                Action::ChooseTarget(target)
            }
            Decision::ChooseCostTargets { .. } => Action::ChooseCostTarget(elves),
            Decision::ChooseEffectOption {
                player: asked,
                option_count,
                ..
            } => {
                assert_eq!((asked, option_count), (player, 2));
                let (original, _) = pending_original_operation(&game).unwrap();
                let cast = original.engine.pending_cast.as_ref().unwrap();
                assert_eq!((cast.spell, cast.is_flashback), (therapy, true));
                assert_eq!(cast.targets_chosen, vec![target]);
                assert!(game.engine.pending_cast.is_none());
                assert_eq!(receipt_at(&game, therapy), None);
                let row = game.stack.last().unwrap();
                assert_eq!(row.source, therapy);
                assert!(row.targets.is_empty());
                return Therapy {
                    game,
                    opponent,
                    therapy,
                    elves,
                };
            }
            other => panic!("unexpected decision: {other:?}"),
        };
        step(&mut game, action).unwrap();
    }
    panic!("the payment never asked");
}

/// A spell with a target loads at such a question and goes on like every other.
/// Its row gets the target after the payment.
#[test]
fn issue1837_cabal_therapy_goes_on_from_a_save_during_its_payment() {
    for player in SEATS {
        let paid = therapy(player);
        let mut asked_game = paid.game.clone();
        let asked = advance_until_decision(&mut asked_game);
        for index in [0u16, 1] {
            let mut ends = Vec::new();
            for route in ["running", "loaded", "loaded and asked again"] {
                let what = format!("{player:?} {index} {route}");
                let mut game = if route == "running" {
                    asked_game.clone()
                } else {
                    reload(&asked_game)
                };
                if route == "loaded and asked again" {
                    assert_eq!(advance_until_decision(&mut game), asked, "{what}");
                }
                step(&mut game, Action::ChooseEffectOption(index))
                    .unwrap_or_else(|error| panic!("{what}: {error}"));
                let decision = advance_until_decision(&mut game);
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{what}: {decision:?}"
                );
                let row = game.stack.iter().find(|item| item.source == paid.therapy);
                assert_eq!(
                    row.unwrap().targets,
                    vec![Target::Player(paid.opponent)],
                    "{what}"
                );
                assert!(receipt_at(&game, paid.therapy).is_some(), "{what}");
                assert_eq!(game.objects.get(paid.elves).zone, Zone::Exile, "{what}");
                let paid_for = text(&game);
                settle(&mut game);
                assert_eq!(game.objects.get(paid.therapy).zone, Zone::Exile, "{what}");
                // Both Heads and the Wolf.
                let board = &game.players[paid.opponent.index()].battlefield;
                assert_eq!(board.len(), 3, "{what}");
                ends.push((paid_for, text(&game)));
            }
            assert!(ends.iter().all(|end| *end == ends[0]), "{player:?} {index}");
        }
    }
}

fn view(state: &GameState, viewer: PlayerId) -> Result<ObservationV5, String> {
    let mut state = state.clone();
    let mut surface = crate::policy_surface_v5::PolicySurfaceV5::new_with_engine_priority_v1();
    surface.next_decision(&mut state)?;
    crate::rl::observe_policy_v5(&state, &surface, viewer, 0, 0, 0, 1).map_err(|error| error.0)
}

/// [`reload`] with the two parts that the saved game leaves out.
fn reload_for_view(state: &GameState) -> GameState {
    let mut loaded = reload(state);
    loaded.observation_journal = state.observation_journal.clone();
    loaded.reveal_meaning_v3 = state.reveal_meaning_v3.clone();
    loaded
}

/// Why no view shows a row that lacks something its cast announced.
const HIDDEN: &str = "stack target specification does not match its definition";

/// The cascade selection is still a frame in the original game. The same
/// advance starts the child spell and pays its only possible sacrifice.
/// A finality counter and Head of the Hunt both want to exile that creature.
#[test]
fn issue1837_cascade_payment_resumes_only_for_the_new_child_spell() {
    for player in SEATS {
        let mut game = ready_state_for(player);
        let party = put(&mut game, player, "Boarding Party", Zone::Hand);
        let bargain = put(&mut game, player, "Reckoner's Bargain", Zone::Library);
        for _ in 0..4 {
            put(&mut game, player, "Island", Zone::Library);
        }
        let creature = put(&mut game, player, "Llanowar Elves", Zone::Battlefield);
        game.objects
            .get_mut(creature)
            .v4
            .creature_upgrade
            .get_or_insert_with(Default::default)
            .finality = 1;
        put(
            &mut game,
            player.opponent(),
            "Head of the Hunt",
            Zone::Battlefield,
        );
        float(&mut game, player, &[(ManaColor::R, 1), (ManaColor::C, 5)]);
        act(&mut game, Action::CastSpell(party));
        for _ in 0..16 {
            let decision = advance_until_decision(&mut game);
            let action = match decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseEffectOption {
                    source,
                    option_count: 2,
                    ..
                } if source == creature => break,
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
                Decision::ChooseEffectTargets { .. } => {
                    Action::ChooseEffectTarget(Target::Object(bargain))
                }
                other => panic!("unexpected cascade decision: {other:?}"),
            };
            step(&mut game, action).unwrap();
        }
        let (original, operation) = pending_original_operation(&game).unwrap();
        assert!(matches!(operation, OperationV1::Advance));
        assert!(original.engine.pending_cast.is_none());
        assert_eq!(original.objects.get(bargain).zone, Zone::Exile);
        assert_eq!(game.stack.last().unwrap().source, bargain);
        assert!(receipt_at(&game, bargain).is_none());
        let mut changed = game.clone();
        changed.stack.last_mut().unwrap().kicked = true;
        check_refused(&changed, "changed cascade child");
        let mut changed = game.clone();
        let question = changed
            .engine
            .linked_aura_operation_v1
            .pending_meddling_mage_v1
            .as_mut()
            .unwrap();
        question.original.engine.pending_effect = None;
        check_refused(&changed, "missing cascade parent");
        for index in [0, 1] {
            let mut live = game.clone();
            let mut loaded = reload(&game);
            let mut asked = reload(&game);
            assert_eq!(
                advance_until_decision(&mut asked),
                advance_until_decision(&mut live)
            );
            for current in [&mut live, &mut loaded, &mut asked] {
                step(current, Action::ChooseEffectOption(index)).unwrap();
                settle(current);
                assert!(receipt_at(current, bargain).is_some());
                assert_eq!(current.objects.get(creature).zone, Zone::Exile);
                assert_eq!(current.objects.get(party).zone, Zone::Battlefield);
                assert_eq!(current.players[player.index()].hand.len(), 2);
            }
            assert_eq!(text(&live), text(&loaded));
            assert_eq!(text(&live), text(&asked));
        }
    }
}

/// The row is still unpaid, but the announced target is already public.
#[test]
fn issue1837_payment_views_show_the_announced_therapy_target() {
    for player in SEATS {
        let paid = therapy(player);
        let loaded = reload_for_view(&paid.game);
        for (what, game) in [("running", &paid.game), ("loaded", &loaded)] {
            for viewer in SEATS {
                let what = format!("{player:?} seen by {viewer:?}, {what}");
                let shown = view(game, viewer).unwrap_or_else(|error| panic!("{what}: {error}"));
                let [row] = shown.projection.surface.stack.as_slice() else {
                    panic!("{what}: expected the unpaid spell");
                };
                assert_eq!(row.source.arena_id, paid.therapy.0);
                assert_eq!(
                    row.targets,
                    [TargetRefV1::Player {
                        player: paid.opponent.into()
                    }]
                );
                assert!(row.paid_cost_refs.is_empty());
            }
        }

        let mut game = loaded;
        act(&mut game, Action::ChooseEffectOption(0));
        // The Wolf comes first.
        act(&mut game, Action::Pass);
        act(&mut game, Action::Pass);
        for viewer in SEATS {
            let seen = view(&game, viewer).unwrap_or_else(|error| panic!("{viewer:?}: {error}"));
            let [row] = seen.projection.surface.stack.as_slice() else {
                panic!("{:?}", seen.projection.surface.stack);
            };
            assert_eq!(row.source.arena_id, paid.therapy.0);
            assert_eq!(
                row.targets,
                vec![TargetRefV1::Player {
                    player: PlayerSeatV1::from(paid.opponent)
                }]
            );
        }
    }
}

/// A spell without targets. Its payment asks which effect exiles the card that
/// pays for it.
struct Announcement {
    what: &'static str,
    spell: &'static str,
    mana: &'static [(ManaColor, u8)],
    /// The answer to the choice after the cast. Without one there is a single
    /// possibility, and the engine takes it in the advance that pays.
    choice: Option<Action>,
    pays: (&'static str, Zone),
    /// What pays for the other choice.
    other: Option<(&'static str, Zone)>,
    /// The mana that stays in the pool.
    left: u8,
    /// The finished row.
    row: Row,
    /// The unpaid row already agrees with the finished row.
    shown: bool,
}

/// Mode, X, kicked, and with its optional cost paid.
type Row = (u8, u16, bool, bool);

fn announcements() -> Vec<Announcement> {
    const BOLT: (&str, Zone) = ("Lightning Bolt", Zone::Hand);
    const ENFORCER: (&str, Zone) = ("Myr Enforcer", Zone::Battlefield);

    let demand = |what, mode: Option<u8>, pays, other, row, shown| Announcement {
        what,
        spell: "Demand Answers",
        mana: &[(ManaColor::R, 1), (ManaColor::C, 1)],
        choice: mode.map(Action::ChooseSpellMode),
        pays,
        other,
        left: 0,
        row,
        shown,
    };
    // Kicked or not, it is cast from the graveyard with retrace.
    let consult = |what, kicked, left| Announcement {
        what,
        spell: "Consult the Star Charts",
        mana: &[(ManaColor::U, 2), (ManaColor::C, 2)],
        choice: Some(Action::ChooseKicker(kicked)),
        pays: ("Island", Zone::Hand),
        other: None,
        left,
        row: (0, 0, kicked, false),
        shown: !kicked,
    };
    vec![
        demand(
            "the second mode",
            Some(1),
            BOLT,
            Some(ENFORCER),
            (1, 0, false, false),
            false,
        ),
        demand(
            "the second mode, the only one possible",
            None,
            BOLT,
            None,
            (1, 0, false, false),
            false,
        ),
        demand(
            "the first mode",
            Some(0),
            ENFORCER,
            Some(BOLT),
            (0, 0, false, false),
            true,
        ),
        Announcement {
            what: "X = 1",
            spell: "Sickening Dreams",
            mana: &[(ManaColor::B, 1), (ManaColor::C, 1)],
            choice: Some(Action::ChooseEffectOption(1)),
            pays: BOLT,
            other: None,
            left: 0,
            row: (0, 1, false, false),
            shown: false,
        },
        consult("kicked", true, 0),
        consult("not kicked", false, 2),
        Announcement {
            what: "bargained",
            spell: "Beseech the Mirror",
            mana: &[(ManaColor::B, 3), (ManaColor::C, 1)],
            choice: Some(Action::ChooseEffectOption(1)),
            pays: ENFORCER,
            other: None,
            left: 0,
            row: (0, 0, false, true),
            shown: false,
        },
    ]
}

/// `player` announced the spell, and its payment asks.
struct Announced {
    game: GameState,
    spell: ObjectId,
    paid_with: ObjectId,
}

fn row_of(state: &GameState, spell: ObjectId) -> Row {
    let item = state.stack.iter().find(|item| item.source == spell);
    let item = item.unwrap();
    (
        item.mode_chosen,
        item.v4.x_value,
        item.kicked,
        item.v4.optional_additional_cost_paid.is_some(),
    )
}

fn announced(cast: &Announcement, player: PlayerId) -> Announced {
    let what = format!("{player:?}, {}, {}", cast.spell, cast.what);
    let opponent = player.opponent();
    let mut game = ready_state_for(player);
    crate::rl::enable_public_shroud_v1(&mut game);
    for _ in 0..3 {
        put(&mut game, player, "Island", Zone::Library);
    }
    // Both want the creature that dies, or both the discarded card.
    let exilers = if cast.pays.1 == Zone::Battlefield {
        ["Head of the Hunt"; 2]
    } else {
        ["Dauthi Voidwalker", "Sanctifier en-Vec"]
    };
    for name in exilers {
        put(&mut game, opponent, name, Zone::Battlefield);
    }
    let from = if cast.spell == "Consult the Star Charts" {
        // Wrenn and Six's emblem gives it retrace. Painter's Servant makes the
        // land black, so that Sanctifier en-Vec wants it too.
        crate::eternal_vintage_e7b_v1::e7b_state(&mut game).wrenn_emblems[player.index()] = 1;
        let painter = put(&mut game, opponent, "Painter's Servant", Zone::Battlefield);
        let painter = &mut game.objects.get_mut(painter).v4;
        painter.chosen_color = Some(ManaColor::B);
        painter.layer_timestamp = Some(1);
        Zone::Graveyard
    } else {
        Zone::Hand
    };
    let paid_with = put(&mut game, player, cast.pays.0, cast.pays.1);
    if let Some((name, zone)) = cast.other {
        put(&mut game, player, name, zone);
    }
    let spell = put(&mut game, player, cast.spell, from);
    float(&mut game, player, cast.mana);

    act(&mut game, Action::CastSpell(spell));
    if let Some(choice) = &cast.choice {
        act(&mut game, choice.clone());
    }
    let decision = advance_until_decision(&mut game);
    assert!(
        matches!(
            decision,
            Decision::ChooseEffectOption { player: asked, option_count: 2, .. } if asked == player
        ),
        "{what}: {decision:?}"
    );
    let (original, _) = pending_original_operation(&game).unwrap();
    let pending = original.engine.pending_cast.as_ref().unwrap();
    assert_eq!(pending.spell, spell, "{what}");
    assert!(pending.targets_chosen.is_empty(), "{what}");
    // A choice that the engine made is not in the original world.
    assert_eq!(
        pending.mode_chosen.is_none(),
        cast.choice.is_none(),
        "{what}"
    );
    assert!(game.engine.pending_cast.is_none(), "{what}");
    assert_eq!(receipt_at(&game, spell), None, "{what}");
    let row = row_of(&game, spell);
    assert_eq!(row, (0, 0, false, false), "{what}");
    assert_eq!(row == cast.row, cast.shown, "{what}");
    Announced {
        game,
        spell,
        paid_with,
    }
}

/// The row gets the mode, X and the kicker after the payment, also in a loaded
/// game. Every answer pays the same way in the running and in the loaded game.
#[test]
fn issue1837_an_announced_choice_goes_on_from_a_save_during_its_payment() {
    for (player, cast) in SEATS
        .into_iter()
        .flat_map(|seat| announcements().into_iter().map(move |cast| (seat, cast)))
    {
        let paid = announced(&cast, player);
        for index in [0u16, 1] {
            let mut ends = Vec::new();
            for route in ["running", "loaded", "loaded and asked again"] {
                let what = format!("{player:?}, {}, {}, {index} {route}", cast.spell, cast.what);
                let mut game = if route == "running" {
                    paid.game.clone()
                } else {
                    reload(&paid.game)
                };
                if route == "loaded and asked again" {
                    let decision = advance_until_decision(&mut game);
                    let asked = advance_until_decision(&mut paid.game.clone());
                    assert_eq!(decision, asked, "{what}");
                    assert_eq!(text(&game), text(&paid.game), "{what}");
                }
                step(&mut game, Action::ChooseEffectOption(index))
                    .unwrap_or_else(|error| panic!("{what}: {error}"));
                let decision = advance_until_decision(&mut game);
                assert!(
                    matches!(decision, Decision::CastSpellOrPass { .. }),
                    "{what}: {decision:?}"
                );
                assert_eq!(row_of(&game, paid.spell), cast.row, "{what}");
                assert!(receipt_at(&game, paid.spell).is_some(), "{what}");
                let own = &game.players[player.index()];
                assert_eq!(own.mana_pool.iter().sum::<u8>(), cast.left, "{what}");
                assert_eq!(game.objects.get(paid.paid_with).zone, Zone::Exile, "{what}");
                assert_eq!(
                    crate::eternal_e9b_v1::has_void_counter(&game, paid.paid_with),
                    cast.pays.1 == Zone::Hand && index == 1,
                    "{what}"
                );
                let paid_for = text(&game);
                match cast.spell {
                    "Demand Answers" => {
                        settle(&mut game);
                        let kept = usize::from(cast.pays.1 == Zone::Battlefield);
                        let own = &game.players[player.index()];
                        assert_eq!(own.hand.len(), kept + 2, "{what}");
                    }
                    "Sickening Dreams" => {
                        settle(&mut game);
                        assert_eq!(SEATS.map(|seat| game.players[seat.index()].life), [19, 19]);
                    }
                    // These two ask more questions when they resolve.
                    _ => {}
                }
                ends.push((paid_for, text(&game)));
            }
            assert!(
                ends.iter().all(|end| *end == ends[0]),
                "{player:?}, {}, {}, {index}",
                cast.spell,
                cast.what
            );
        }
    }
}

/// Project the announcement for both players. A bargained spell still
/// refuses because the public row has no optional cost field.
#[test]
fn issue1837_payment_views_show_mode_x_and_kicker_but_refuse_unrepresented_costs() {
    for (player, cast) in SEATS
        .into_iter()
        .flat_map(|seat| announcements().into_iter().map(move |cast| (seat, cast)))
    {
        let paid = announced(&cast, player);
        let shown = |game: &GameState, viewer: PlayerId, what: &str| {
            let seen = view(game, viewer).unwrap_or_else(|error| panic!("{what}: {error}"));
            let [row] = seen.projection.surface.stack.as_slice() else {
                panic!("{what}: {:?}", seen.projection.surface.stack);
            };
            assert_eq!(row.source.arena_id, paid.spell.0, "{what}");
            let (mode, x, kicked, _) = cast.row;
            assert_eq!(
                (row.mode_chosen, row.x_value, row.kicked),
                (mode, x, kicked),
                "{what}"
            );
            row.paid_cost_refs.len()
        };

        let loaded = reload_for_view(&paid.game);
        for (route, game) in [("running", &paid.game), ("loaded", &loaded)] {
            for viewer in SEATS {
                let what = format!(
                    "{player:?}, {}, {}, {route}, seen by {viewer:?}",
                    cast.spell, cast.what
                );
                if !cast.row.3 {
                    assert_eq!(shown(game, viewer, &what), 0, "{what}");
                } else {
                    let error = view(game, viewer).unwrap_err();
                    assert!(error.contains(HIDDEN), "{what}: {error}");
                }
            }
        }

        let mut game = loaded;
        act(&mut game, Action::ChooseEffectOption(0));
        if cast.pays.1 == Zone::Battlefield {
            // The Wolf comes first.
            act(&mut game, Action::Pass);
            act(&mut game, Action::Pass);
        }
        for viewer in SEATS {
            let what = format!(
                "{player:?}, {}, {}, paid, seen by {viewer:?}",
                cast.spell, cast.what
            );
            assert_eq!(shown(&game, viewer, &what), 1, "{what}");
        }
    }
}
