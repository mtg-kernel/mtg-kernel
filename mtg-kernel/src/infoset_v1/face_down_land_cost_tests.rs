//! A face-down permanent is a 2/2 creature and not a land (708.2a), so nobody
//! can pay "Sacrifice a land" with one, whatever the card is (#1738).
use super::*;
use crate::effect::EffectObjectBinding;
use crate::engine::OptionalCostChoice;
use crate::state::Step;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const OCULUS: &str = "Abhorrent Oculus";
const ORB: &str = "Zuran Orb";
const RAZE: &str = "Raze";
const ROBBERY: &str = "Highway Robbery";
const EDGE: &str = "Edge of Autumn";

/// The card that lies face down, one per game. The rest of a game is the same.
const HIDDEN: [&str; 2] = ["Forest", "Lightning Bolt"];

/// The four ways to pay with a land in these games.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outlet {
    /// The cost of an ability.
    Orb,
    /// An additional cost of a spell.
    Raze,
    /// A cost that is paid while the spell resolves.
    Robbery,
    /// Edge of Autumn's cycling: the cost of an ability in hand.
    Cycling,
}

const OUTLETS: [Outlet; 4] = [Outlet::Orb, Outlet::Raze, Outlet::Robbery, Outlet::Cycling];

/// The ones that also run in a session.
const IN_SESSIONS: [Outlet; 3] = [Outlet::Orb, Outlet::Raze, Outlet::Robbery];

struct Table {
    lists: [Vec<u16>; 2],
    hidden: ObjectId,
    /// `me`'s face-up lands.
    lands: Vec<ObjectId>,
    /// The opponent's land, for Raze.
    target: ObjectId,
    orb: ObjectId,
}

fn def(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

fn saved(state: &GameState) -> Vec<u8> {
    serde_json::to_vec(state).unwrap()
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&saved(state)).unwrap()
}

/// Answers `state`'s decisions with `answer` until it returns `None`.
fn drive(state: &mut GameState, mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>) {
    for _ in 0..200 {
        let decision = advance_until_decision(state);
        let Some(action) = answer(state, &decision) else {
            return;
        };
        act(state, action).unwrap();
    }
    panic!("the wanted decision never came");
}

/// Puts `player`'s first `name` from their library onto the battlefield.
fn put(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card = *state.players[player.index()]
        .library
        .iter()
        .find(|id| state.objects.get(**id).card_def == def(name))
        .unwrap();
    propose_and_commit(
        state,
        ProposedEvent::zone_change_to_battlefield_under_controller(card, player),
    );
    card
}

/// `me`'s main phase after the opponent's first turn, in which Abhorrent
/// Oculus manifested `hidden`. `me` also has Zuran Orb, `lands` Mountains,
/// Raze and Highway Robbery in hand, and mana for either. For `Cycling` they
/// have drawn Edge of Autumn this turn, otherwise an Island.
fn game(me: PlayerId, hidden: &str, lands: usize, outlet: Outlet) -> (GameState, Table) {
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let drawn = if outlet == Outlet::Cycling {
        EDGE
    } else {
        "Island"
    };
    let order = |first: &str, second: &str| {
        let mut names = vec![OCULUS, RAZE, ROBBERY, first, "Island", drawn];
        names.extend([ORB, second, "Mountain", "Mountain"]);
        names.extend(["Island"; 4]);
        ids(&names)
    };
    let other = HIDDEN.into_iter().find(|name| *name != hidden).unwrap();
    let theirs = [&["Lightning Bolt"][..], &["Island"; 8][..]].concat();
    let mut lists = [order(HIDDEN[0], HIDDEN[1]), ids(&theirs)];
    let mut libraries = [order(hidden, other), ids(&theirs)];
    if me == PlayerId::P1 {
        lists.swap(0, 1);
        libraries.swap(0, 1);
    }
    let mut state = copy_game_starting(&libraries, &ALTERNATE_THREE, me);
    let oculus = hand_card(&state, me, def(OCULUS));
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(oculus, Zone::Battlefield),
    );
    let orb = put(&mut state, me, ORB);
    let lands = (0..lands)
        .map(|_| put(&mut state, me, "Mountain"))
        .collect();
    let target = put(&mut state, me.opponent(), "Island");
    let card = state.players[me.index()].library[0];
    assert_eq!(state.objects.get(card).card_def, def(hidden));
    drive(&mut state, |state, decision| match decision {
        Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(Vec::new())),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(card)));
            Some(Action::ChooseEffectTarget(Target::Object(card)))
        }
        Decision::CastSpellOrPass { player, .. }
            if *player == me
                && state.active_player == me
                && state.step == Step::Main1
                && state.objects.get(card).zone == Zone::Battlefield =>
        {
            None
        }
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("unexpected choice: {other:?}"),
    });
    assert!(crate::eternal_legacy_e7a_v1::manifested(&state, card));
    float(&mut state, me, &[(ManaColor::R, 1), (ManaColor::C, 1)]);
    let table = Table {
        lists,
        hidden: card,
        lands,
        target,
        orb,
    };
    (state, table)
}

/// The action that starts `outlet`, and whether the menu offers it.
fn start(state: &mut GameState, me: PlayerId, outlet: Outlet, table: &Table) -> (Action, bool) {
    let Decision::CastSpellOrPass {
        castable_spells,
        activatable_abilities,
        ..
    } = advance_until_decision(state)
    else {
        panic!("{me:?} has priority");
    };
    let name = match outlet {
        Outlet::Orb => {
            let offered = activatable_abilities.contains(&(table.orb, 0));
            return (Action::ActivateAbility(table.orb, 0), offered);
        }
        Outlet::Cycling => {
            let edge = hand_card(state, me, def(EDGE));
            let offered = activatable_abilities.contains(&(edge, 0));
            return (Action::ActivateAbility(edge, 0), offered);
        }
        Outlet::Raze => RAZE,
        Outlet::Robbery => ROBBERY,
    };
    let spell = hand_card(state, me, def(name));
    (Action::CastSpell(spell), castable_spells.contains(&spell))
}

/// Starts `outlet` and stops where `me` chooses a land. Without a land, stops
/// at Highway Robbery's offer instead.
fn open(state: &mut GameState, me: PlayerId, outlet: Outlet, table: &Table) {
    let (action, offered) = start(state, me, outlet, table);
    assert!(offered);
    act(state, action).unwrap();
    drive(state, |_, decision| match decision {
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(table.target))),
        Decision::ChooseOptionalCost { .. } if table.lands.is_empty() => None,
        Decision::ChooseOptionalCost { .. } => Some(Action::ChooseOptionalCost(
            OptionalCostChoice::SacrificeLand,
        )),
        Decision::ChooseCostTargets { .. } => None,
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("unexpected choice: {other:?}"),
    });
}

/// Pays for `outlet` with `me`'s first land and returns the lands they were
/// asked to choose from, if they were asked.
fn pay(state: &mut GameState, me: PlayerId, table: &Table, label: &str) -> Option<Vec<ObjectId>> {
    let payable = !table.lands.is_empty();
    let mut asked = None;
    drive(state, |state, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(!legal_targets.contains(&Target::Object(table.hidden)));
            Some(Action::ChooseTarget(Target::Object(table.target)))
        }
        Decision::ChooseOptionalCost {
            sacrifice_payable, ..
        } => {
            assert_eq!(*sacrifice_payable, payable, "{label}");
            let choice = if payable {
                OptionalCostChoice::SacrificeLand
            } else {
                OptionalCostChoice::Decline
            };
            Some(Action::ChooseOptionalCost(choice))
        }
        Decision::ChooseCostTargets {
            player, candidates, ..
        } => {
            assert_eq!(*player, me, "{label}");
            asked = Some(candidates.clone());
            Some(Action::ChooseCostTarget(table.lands[0]))
        }
        Decision::CastSpellOrPass { .. } => {
            let moved = |id: &ObjectId| state.objects.get(*id).zone != Zone::Battlefield;
            let mut permanents = table.lands.iter().chain([&table.hidden]);
            let done = state.stack.is_empty() || permanents.any(moved);
            (!done).then_some(Action::Pass)
        }
        other => panic!("{label}: unexpected choice: {other:?}"),
    });
    asked
}

/// With no face-up land there is nothing to pay with. With one, it is paid
/// without a question, or offered alone where every choice is asked. With two,
/// `me` chooses between those two. All of it before or after a reload.
#[test]
fn issue1738_only_a_face_up_land_pays_for_sacrifice_a_land() {
    let boards = HIDDEN
        .into_iter()
        .flat_map(|h| [0, 1, 2].map(|n| (h, n)))
        .flat_map(|(h, n)| OUTLETS.map(|o| (h, n, o)));
    for ((hidden, lands, outlet), me) in boards.flat_map(|b| SEATS.map(|me| (b, me))) {
        let (live, table) = game(me, hidden, lands, outlet);
        for (from, at) in [(reload(&live), "saved"), (live, "live")] {
            for neutral in [false, true] {
                let label = format!("{me:?}, {hidden}, {lands}, {at}, {outlet:?}, {neutral}");
                let mut state = from.clone();
                state.engine.spellbench_neutral_v1.choices = neutral;
                let (action, offered) = start(&mut state, me, outlet, &table);
                // Highway Robbery asks for a land only as it resolves.
                let castable = lands > 0 || outlet == Outlet::Robbery;
                assert_eq!(offered, castable, "{label}");
                if !offered {
                    let before = saved(&state);
                    assert!(act(&mut state, action).is_err(), "{label}");
                    assert!(saved(&state) == before, "{label}: the refusal changed it");
                    continue;
                }
                act(&mut state, action).unwrap();
                let asked = pay(&mut state, me, &table, &label);
                let choice = lands == 2 || (neutral && lands == 1);
                assert_eq!(asked, choice.then(|| table.lands.clone()), "{label}");
                let zone = |id: &ObjectId| state.objects.get(*id).zone;
                let zones = table.lands.iter().map(zone).collect::<Vec<_>>();
                let expected = [Zone::Graveyard, Zone::Battlefield];
                assert_eq!(zones, &expected[..lands], "{label}");
                assert_eq!(zone(&table.hidden), Zone::Battlefield, "{label}");
            }
        }
    }
}

/// An answer that names the face-down card is refused and changes nothing.
/// The question stays open for a real land.
#[test]
fn issue1738_an_answer_with_the_face_down_card_is_refused() {
    for me in SEATS {
        for (hidden, outlet) in HIDDEN.into_iter().flat_map(|h| OUTLETS.map(|o| (h, o))) {
            let (mut live, table) = game(me, hidden, 2, outlet);
            open(&mut live, me, outlet, &table);
            for (mut state, at) in [(reload(&live), "saved"), (live, "live")] {
                let label = format!("{me:?}, {hidden}, {outlet:?}, {at}");
                let before = saved(&state);
                let stale = act(&mut state, Action::ChooseCostTarget(table.hidden));
                assert!(stale.is_err(), "{label}");
                assert!(saved(&state) == before, "{label}: the refusal changed it");
                let land = table.lands[1];
                act(&mut state, Action::ChooseCostTarget(land)).unwrap();
                advance_until_decision(&mut state);
                assert_eq!(state.objects.get(land).zone, Zone::Graveyard, "{label}");
            }
        }
    }
}

/// An older save can hold the face-down card as the land that was already
/// chosen. The game stops there, and nothing is sacrificed. These saves are
/// built by hand from today's game.
#[test]
fn issue1738_an_older_save_that_chose_the_face_down_card_stops() {
    for me in SEATS {
        for (hidden, outlet) in HIDDEN.into_iter().flat_map(|h| OUTLETS.map(|o| (h, o))) {
            let label = format!("{me:?}, {hidden}, {outlet:?}");
            let (mut state, table) = game(me, hidden, 2, outlet);
            open(&mut state, me, outlet, &table);
            let card = table.hidden;
            let binding = EffectObjectBinding {
                object: card,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: state.objects.get(card).zone_change_count,
            };
            let engine = &mut state.engine;
            match outlet {
                Outlet::Orb | Outlet::Cycling => {
                    let pending = engine.pending_activation.as_mut().unwrap();
                    pending.object_cost_chosen = vec![binding];
                }
                Outlet::Raze => {
                    let pending = engine.pending_cast.as_mut().unwrap();
                    pending.sacrifice_chosen = vec![card];
                }
                Outlet::Robbery => {
                    let pending = engine.pending_optional_cost_sacrifice.as_mut().unwrap();
                    pending.chosen = vec![card];
                }
            }
            let mut state = reload(&state);
            let decision = advance_until_decision(&mut state);
            let halted = matches!(decision, Decision::Halted { .. });
            assert!(halted, "{label}: {decision:?}");
            for permanent in table.lands.iter().chain([&card]) {
                let zone = state.objects.get(*permanent).zone;
                assert_eq!(zone, Zone::Battlefield, "{label}");
            }
        }
    }
}

/// An older save can stand at Highway Robbery's offer and say that a land can
/// be paid when there is only the face-down card. The game stops there: no
/// answer is taken, and nothing is paid.
#[test]
fn issue1738_an_older_offer_does_not_take_the_face_down_card() {
    for me in SEATS {
        for hidden in HIDDEN {
            let label = format!("{me:?}, {hidden}");
            let (mut state, table) = game(me, hidden, 0, Outlet::Robbery);
            open(&mut state, me, Outlet::Robbery, &table);
            let offer = state.engine.pending_optional_cost.as_mut().unwrap();
            offer.sacrifice_payable = true;
            let mut state = reload(&state);
            let before = saved(&state);
            let hand = state.players[me.index()].hand.clone();
            for answer in [
                Action::ChooseOptionalCost(OptionalCostChoice::SacrificeLand),
                Action::ChooseOptionalCost(OptionalCostChoice::Discard),
                Action::ChooseOptionalCost(OptionalCostChoice::Decline),
                Action::ChooseCostTarget(table.hidden),
            ] {
                assert!(act(&mut state, answer).is_err(), "{label}");
                assert!(saved(&state) == before, "{label}: the refusal changed it");
            }
            let decision = advance_until_decision(&mut state);
            let halted = matches!(decision, Decision::Halted { .. });
            assert!(halted, "{label}: {decision:?}");
            assert_eq!(state.players[me.index()].hand, hand, "{label}");
            let zone = state.objects.get(table.hidden).zone;
            assert_eq!(zone, Zone::Battlefield, "{label}");
        }
    }
}

/// Highway Robbery first offers a cost and then asks for the land. An answer
/// to one of these questions is refused at the other, before and after a
/// reload, and so is a land while no question about one is open.
#[test]
fn issue1738_an_answer_to_another_question_is_refused() {
    let refuse = |state: &GameState, answer: &Action, label: &str| {
        for (mut state, at) in [(state.clone(), "live"), (reload(state), "saved")] {
            let before = saved(&state);
            let refused = act(&mut state, answer.clone()).is_err();
            assert!(refused, "{label}, {at}: {answer:?}");
            assert!(saved(&state) == before, "{label}, {at}: it changed");
        }
    };
    let offer = Action::ChooseOptionalCost(OptionalCostChoice::SacrificeLand);
    for ((hidden, outlet), me) in HIDDEN
        .into_iter()
        .flat_map(|h| OUTLETS.map(|o| (h, o)))
        .flat_map(|b| SEATS.map(|me| (b, me)))
    {
        let label = format!("{me:?}, {hidden}, {outlet:?}");
        let (mut state, table) = game(me, hidden, 2, outlet);
        let picks = [table.lands[0], table.hidden].map(Action::ChooseCostTarget);
        let (action, _) = start(&mut state, me, outlet, &table);
        for pick in &picks {
            refuse(&state, pick, &label);
        }
        act(&mut state, action).unwrap();
        if outlet == Outlet::Robbery {
            drive(&mut state, |_, decision| match decision {
                Decision::ChooseOptionalCost { .. } => None,
                Decision::CastSpellOrPass { .. } => Some(Action::Pass),
                other => panic!("{label}: unexpected choice: {other:?}"),
            });
            for pick in &picks {
                refuse(&state, pick, &label);
            }
            act(&mut state, offer.clone()).unwrap();
        }
        drive(&mut state, |_, decision| match decision {
            Decision::ChooseTargets { .. } => {
                Some(Action::ChooseTarget(Target::Object(table.target)))
            }
            Decision::ChooseCostTargets { .. } => None,
            other => panic!("{label}: unexpected choice: {other:?}"),
        });
        refuse(&state, &offer, &label);
    }
}

/// In a session a player answers with a place in the menu. Each place pays
/// with the land it names, also when the face-down card lies between the two
/// lands and older menus had three places. The third place is refused, and so
/// is an answer that was already given.
#[test]
fn issue1738_each_place_in_the_menu_pays_with_its_own_land() {
    let template = import_template();
    let refuse = |session: &mut FastActorSessionV1, step: (u64, u64), index: u32, at: &str| {
        let before = saved(session.game_state());
        assert!(session.step(step.0, step.1, index).is_err(), "{at}");
        assert!(saved(session.game_state()) == before, "{at}: it changed");
    };
    for ((hidden, outlet), me) in HIDDEN
        .into_iter()
        .flat_map(|h| IN_SESSIONS.map(|o| (h, o)))
        .flat_map(|b| SEATS.map(|me| (b, me)))
    {
        let (mut state, mut table) = game(me, hidden, 1, outlet);
        let second = put(&mut state, me, "Mountain");
        table.lands.push(second);
        let battlefield = &state.players[me.index()].battlefield;
        let place = |card: ObjectId| battlefield.iter().position(|id| *id == card).unwrap();
        assert!(place(table.lands[0]) < place(table.hidden));
        assert!(place(table.hidden) < place(second));
        open(&mut state, me, outlet, &table);
        for (index, from_save) in [(0, false), (0, true), (1, false), (1, true)] {
            let at = format!("{me:?}, {hidden}, {outlet:?}, {index}, {from_save}");
            let game = if from_save {
                reload(&state)
            } else {
                state.clone()
            };
            let mut session =
                FastActorSessionV1::import_infoset_with_surface_v1(&template, game, 0, None);
            let menu = session.diagnostic_current_action_semantics().unwrap();
            let named = menu
                .iter()
                .map(|action| match action {
                    Semantic::ChooseCostTarget { candidate, .. } => ObjectId(candidate.arena_id),
                    other => panic!("{at}: {other:?}"),
                })
                .collect::<Vec<_>>();
            assert_eq!(named, table.lands, "{at}");
            let FastActorResponseV1::Decision(decision) = session.current_response() else {
                panic!("{at}: no decision");
            };
            let step = (decision.episode_id, decision.step);
            refuse(&mut session, step, 2, &at);
            resume_with(&mut session, index).unwrap_or_else(|error| panic!("{at}: {error}"));
            for (land, own) in table.lands.iter().zip([0, 1]) {
                let paid = session.game_state().objects.get(*land).zone == Zone::Graveyard;
                assert_eq!(paid, own == index, "{at}");
            }
            let zone = session.game_state().objects.get(table.hidden).zone;
            assert_eq!(zone, Zone::Battlefield, "{at}");
            refuse(&mut session, step, index, &at);
        }
    }
}

/// `session` must offer `lands` lands to pay with. Without one it stands at
/// Highway Robbery's offer: first whether to pay, then with what.
fn check_menu(session: &mut FastActorSessionV1, lands: usize, at: &str) {
    if lands == 0 {
        answer(
            session,
            |a| matches!(a, Semantic::ChooseOptionalCostUse { use_cost: true, .. }),
            at,
        );
    }
    let menu = session.diagnostic_current_action_semantics().unwrap();
    let offered = menu
        .iter()
        .filter(|action| match action {
            Semantic::ChooseCostTarget { .. } => true,
            Semantic::ChooseOptionalCostWhich { choice, .. } => {
                *choice == OptionalCostChoice::SacrificeLand
            }
            _ => false,
        })
        .count();
    assert_eq!(offered, lands, "{at}: {menu:?}");
}

/// In the game itself, in a reloaded copy and in every export for both
/// players, the menu has the same lands. What a later export gives the
/// opponent, a payload or a refusal, is the same whichever card lies face
/// down. Version 1 has always followed every permanent on the battlefield by
/// its card, so only its menu is checked, and whether there is an export.
#[test]
fn issue1738_menus_and_exports_do_not_show_the_face_down_card() {
    let template = import_template();
    let positions = IN_SESSIONS.map(|outlet| (outlet, 2));
    let positions = positions.into_iter().chain([(Outlet::Robbery, 0)]);
    for ((outlet, lands), me) in positions.flat_map(|p| SEATS.map(|me| (p, me))) {
        let mut exports = Vec::new();
        let mut refused = Vec::new();
        for hidden in HIDDEN {
            let label = format!("{outlet:?}, {lands}, {me:?}, {hidden}");
            let (mut state, table) = game(me, hidden, lands, outlet);
            open(&mut state, me, outlet, &table);
            for (game, at) in [(state.clone(), "live"), (reload(&state), "saved")] {
                let mut session =
                    FastActorSessionV1::import_infoset_with_surface_v1(&template, game, 0, None);
                check_menu(&mut session, lands, &format!("{label}, {at}"));
            }
            for ((mode, export), viewer) in EXPORT_MODES
                .into_iter()
                .flat_map(|mode| SEATS.map(|viewer| (mode, viewer)))
            {
                let at = format!("{label}, {mode}, {viewer:?}");
                let result = export(&token_input(&state, viewer, &table.lists));
                match &result {
                    Ok(out) => {
                        let payload = PayloadV1::new(out, &template, viewer, 0).unwrap();
                        let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                        let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                        check_menu(&mut imported, lands, &at);
                    }
                    // A later version may refuse a history with a card that
                    // one player couldn't identify.
                    Err(ExportErrorV1::Refused { .. }) if mode != "v1" => {}
                    // Highway Robbery is still resolving, and the opponent saw
                    // a card of that name leave the hand.
                    Err(ExportErrorV1::Refused { detail, .. })
                        if outlet == Outlet::Robbery
                            && viewer != me
                            && *detail == crate::infoset_v1::export::R1_SAME_NAME_HAND_DETAIL => {}
                    Err(error) => panic!("{at}: {error:?}"),
                }
                if mode == "v1" {
                    refused.push(result.is_err());
                }
                if viewer != me && mode != "v1" {
                    exports.push(result.map(|out| out.bytes));
                }
            }
        }
        let (forest, bolt) = exports.split_at(EXPORT_MODES.len() - 1);
        assert!(forest == bolt, "{outlet:?}, {lands}, {me:?}");
        let (forest, bolt) = refused.split_at(SEATS.len());
        assert_eq!(forest, bolt, "{outlet:?}, {lands}, {me:?}");
    }
}

/// Boarding Party's cascade finds Monstrous Emergence, which `me` can pay for
/// with the creature card in their hand. An export for the opponent has a
/// Forest in that hidden place instead, so there nobody could pay. The offer
/// says nothing about lands, so it stays open in every export, and `me` can
/// decline it.
#[test]
fn issue1738_an_offer_that_a_hidden_hand_pays_for_stays_open_in_exports() {
    let template = import_template();
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let troll = def("Troll of Khazad-dum");
    for me in SEATS {
        let them = me.opponent();
        let mine = [
            "Boarding Party",
            "Troll of Khazad-dum",
            "Monstrous Emergence",
        ];
        let mine = [&mine[..], &["Forest"; 5][..]].concat();
        let theirs = [&["Island"; 6][..], &["Llanowar Elves"][..]].concat();
        let mut lists = [ids(&mine), ids(&theirs)];
        if me == PlayerId::P1 {
            lists.swap(0, 1);
        }
        let mut state = copy_game_starting(&lists, &[me, me, them, them], me);
        put(&mut state, them, "Llanowar Elves");
        float(&mut state, me, &[(ManaColor::R, 1), (ManaColor::C, 5)]);
        advance_until_decision(&mut state);
        let party = hand_card(&state, me, def("Boarding Party"));
        act(&mut state, Action::CastSpell(party)).unwrap();
        drive(&mut state, |_, decision| match decision {
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            Decision::ChooseEffectOption { player, .. } => {
                assert_eq!(*player, me);
                None
            }
            other => panic!("{me:?}: unexpected choice: {other:?}"),
        });
        for ((mode, export), viewer) in EXPORT_MODES
            .into_iter()
            .flat_map(|mode| SEATS.map(|viewer| (mode, viewer)))
        {
            let at = format!("{me:?}, {mode}, {viewer:?}");
            let out = match export(&token_input(&state, viewer, &lists)) {
                Ok(out) => out,
                Err(ExportErrorV1::Refused { .. }) if mode != "v1" => continue,
                Err(error) => panic!("{at}: {error:?}"),
            };
            let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
            let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
            let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
            let game = imported.game_state();
            let hand = &game.players[me.index()].hand;
            let holds_troll = hand
                .iter()
                .any(|id| game.objects.get(*id).card_def == troll);
            assert_eq!(holds_troll, viewer == me, "{at}");
            let menu = imported.diagnostic_current_action_semantics().unwrap();
            let offered = menu
                .iter()
                .filter(|action| matches!(action, Semantic::ChooseEffectOption { .. }))
                .count();
            assert_eq!((offered, menu.len()), (2, 2), "{at}: {menu:?}");
            let decline = |a: &Semantic| {
                matches!(
                    a,
                    Semantic::ChooseEffectOption {
                        option_index: 1,
                        ..
                    }
                )
            };
            answer(&mut imported, decline, &at);
        }
    }
}

/// `me` at the question which card Crabomination casts, the decks, and Crop
/// Rotation and Lightning Bolt. `me`'s only land is the land side of
/// Shatterskull Smashing. Crabomination exiles the opponent's top card, an
/// Island, and Lightning Bolt from their hand. It exiles Crop Rotation from
/// their graveyard too, unless `me` has done that with Tormod's Crypt before.
fn crabomination_asks(me: PlayerId, crypt: bool) -> (GameState, [Vec<u16>; 2], [ObjectId; 2]) {
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let them = me.opponent();
    let [crab, land, tomb] = ["Crabomination", "Shatterskull Smashing", "Tormod's Crypt"];
    let mine = [&["Island", crab, land, tomb][..], &["Island"; 5][..]].concat();
    let theirs = [&["Crop Rotation", "Lightning Bolt"][..], &["Island"; 7][..]].concat();
    let mut lists = [ids(&mine), ids(&theirs)];
    if me == PlayerId::P1 {
        lists.swap(0, 1);
    }
    let mut state = copy_game_starting(&lists, &[them, them], me);
    let cards = ["Crop Rotation", "Lightning Bolt"].map(|name| hand_card(&state, them, def(name)));
    let discard = ProposedEvent::zone_change(cards[0], Zone::Graveyard);
    propose_and_commit(&mut state, discard);
    let library = &state.players[me.index()].library;
    let land = library
        .iter()
        .copied()
        .find(|id| state.objects.get(*id).card_def == def(land))
        .unwrap();
    let entry = ProposedEvent::transformed_battlefield_return(land, 1, me);
    propose_and_commit(&mut state, entry);
    assert_eq!(state.objects.get(land).v4.face_index, 1);
    let mut tomb = crypt.then(|| put(&mut state, me, tomb));
    put(&mut state, me, crab);
    drive(&mut state, |state, decision| match decision {
        Decision::CastSpellOrPass { player, .. } => {
            assert!(!state.stack.is_empty(), "{me:?}: no question");
            match tomb {
                Some(card) if *player == me && state.stack.len() == 1 => {
                    tomb = None;
                    Some(Action::ActivateAbility(card, 0))
                }
                _ => Some(Action::Pass),
            }
        }
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(them))),
        Decision::ChooseEffectTargets {
            player,
            legal_targets,
            ..
        } => {
            assert_eq!(*player, me);
            let offered = if crypt { &cards[1..] } else { &cards[..] };
            let offered = offered.iter().copied().map(Target::Object);
            assert_eq!(*legal_targets, offered.collect::<Vec<_>>());
            None
        }
        other => panic!("{me:?}: unexpected choice: {other:?}"),
    });
    assert!(tomb.is_none());
    for card in cards {
        assert_eq!(state.objects.get(card).zone, Zone::Exile);
    }
    (state, lists, cards)
}

/// The same question in an older game, whose list lacks `missing`.
fn list_without(today: &GameState, missing: ObjectId) -> GameState {
    use crate::effect::{EffectTargetSelectionPurpose, PendingEffectChoice};
    let mut state = today.clone();
    let pending = state.engine.pending_effect.as_mut().unwrap();
    let Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = pending.choice.take()
    else {
        panic!("Crabomination asks");
    };
    let mut choice = *choice;
    let kept = |target: &Target| *target != Target::Object(missing);
    choice.candidates.retain(kept);
    choice.bindings.retain(|card| card.object != missing);
    crate::eternal_cards_v1::e3::offer(pending, choice);
    reload(&state)
}

/// An older game didn't count Shatterskull's land side as a land, so
/// Crabomination offered only Lightning Bolt. An export of that game stops for
/// both players, although it names no card in the log of the open resolution:
/// the history names Crop Rotation. Exports of today's list go on, and so do
/// exports of a game in which Tormod's Crypt had exiled Crop Rotation.
#[test]
fn issue1738_an_exported_list_without_a_castable_card_stops() {
    use crate::rl::TerminalClassificationV1::Halted;
    let template = import_template();
    for me in SEATS {
        let (today, lists, cards) = crabomination_asks(me, false);
        let older = list_without(&today, cards[0]);
        let (crypt, _, _) = crabomination_asks(me, true);
        for (state, name, offered) in [
            (&today, "today's list", Some(2)),
            (&older, "an older list", None),
            (&crypt, "exiled before", Some(1)),
        ] {
            for ((mode, export), viewer) in EXPORT_MODES
                .into_iter()
                .flat_map(|mode| SEATS.map(|viewer| (mode, viewer)))
            {
                let at = format!("{me:?}, {name}, {mode}, {viewer:?}");
                let out = match export(&token_input(state, viewer, &lists)) {
                    Ok(out) => out,
                    Err(ExportErrorV1::Refused { .. }) if mode != "v1" => continue,
                    Err(error) => panic!("{at}: {error:?}"),
                };
                let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                let Some(offered) = offered else {
                    match imported.current_response() {
                        FastActorResponseV1::Terminal(end) => {
                            assert_eq!(end.terminal_classification, Halted, "{at}");
                        }
                        other => panic!("{at}: {other:?}"),
                    }
                    continue;
                };
                let menu = imported.diagnostic_current_action_semantics().unwrap();
                let cast =
                    |action: &Semantic| matches!(action, Semantic::ChooseEffectTarget { .. });
                let count = menu.iter().filter(|action| cast(action)).count();
                assert_eq!(count, offered, "{at}: {menu:?}");
                answer(&mut imported, cast, &at);
            }
        }
    }
}
