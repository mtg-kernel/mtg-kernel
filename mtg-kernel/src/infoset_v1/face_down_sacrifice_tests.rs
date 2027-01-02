//! A face-down permanent is a 2/2 creature without a name or abilities, and
//! not a land (708.2a). Sacrificing one sets off neither Baloth Prime nor a
//! hidden Heaped Harvest, whatever the card is (#1633).
use super::*;
use crate::eternal_legacy_e7a_v1::manifested;
use crate::state::Step;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const BALOTH: &str = "Baloth Prime";
const OCULUS: &str = "Abhorrent Oculus";
const BARGAIN: &str = "Reckoner's Bargain";
const EDICT: &str = "Diabolic Edict";
const HARVEST: &str = "Heaped Harvest";

/// The cards that lie face down, one per game. The rest of a game is the
/// same: the deck lists, the choices and what the opponent sees.
const HIDDEN: [&str; 3] = ["Forest", HARVEST, "Lightning Bolt"];

/// What makes `me` sacrifice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outlet {
    /// `me` pays a cost with it.
    Bargain,
    /// The opponent's spell makes `me` do it as it resolves.
    Edict,
}

fn def(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// `me`'s first main phase, with Baloth Prime and Abhorrent Oculus on the
/// battlefield. `top` is the top card of their library, above an Island.
/// Returns the game, the deck lists and Baloth Prime.
fn game(me: PlayerId, top: &str) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let islands = ["Island"; 6];
    let rest = [&HIDDEN[..], &["Blood Moon", "Wasteland"][..], &islands[..]].concat();
    let listed = [&[BALOTH, OCULUS, BARGAIN][..], &rest[..]].concat();
    // An export fills the opponent's unknown hand with the first cards of their
    // list in definition order: Island, Lightning Bolt, Mountain. With more
    // Islands the Bolt would go to the library, and passes would be skipped.
    let theirs = [
        &["Lightning Bolt", EDICT, "Island"][..],
        &["Mountain"; 6][..],
    ]
    .concat();
    let mut others = rest;
    others.remove(others.iter().position(|name| *name == top).unwrap());
    others.retain(|name| *name != "Island");
    let ordered = [
        &[BALOTH, OCULUS, BARGAIN, top, "Island"][..],
        &others[..],
        &islands[1..],
    ]
    .concat();
    assert_eq!(ordered.len(), listed.len());
    let mut lists = [ids(&listed), ids(&theirs)];
    let mut order = [ids(&ordered), ids(&theirs)];
    if me == PlayerId::P1 {
        lists.swap(0, 1);
        order.swap(0, 1);
    }
    let mut state = copy_game_starting(&order, &ALTERNATE_THREE, me);
    for name in [BALOTH, OCULUS] {
        let card = hand_card(&state, me, def(name));
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(card, Zone::Battlefield),
        );
    }
    let library = &state.players[me.index()].library;
    assert_eq!(state.objects.get(library[0]).card_def, def(top));
    assert_eq!(state.objects.get(library[1]).card_def, def("Island"));
    let baloth = *state.players[me.index()]
        .battlefield
        .iter()
        .find(|id| state.objects.get(**id).card_def == def(BALOTH))
        .unwrap();
    (state, lists, baloth)
}

/// Answers `state`'s decisions with `answer` until it returns `None`.
fn drive(state: &mut GameState, mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>) {
    for _ in 0..120 {
        let decision = advance_until_decision(state);
        let Some(action) = answer(state, &decision) else {
            return;
        };
        act(state, action).unwrap();
    }
    panic!("the wanted decision never came");
}

/// Goes on to the opponent's upkeep, where Abhorrent Oculus manifests the
/// top card of `me`'s library, and stops when `next` has priority.
fn manifest(state: &mut GameState, me: PlayerId, next: PlayerId) -> ObjectId {
    let card = state.players[me.index()].library[0];
    drive(state, |state, decision| match decision {
        Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(Vec::new())),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(card)));
            Some(Action::ChooseEffectTarget(Target::Object(card)))
        }
        Decision::CastSpellOrPass { player, .. }
            if manifested(state, card) && state.stack.is_empty() && *player == next =>
        {
            None
        }
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(state.step, Step::Upkeep);
    assert_eq!(state.active_player, me.opponent());
    assert!(state.objects.get(card).v4.face_down_v1.is_some());
    card
}

/// `me` sacrifices `card` to `outlet`. Stops at the next priority, when the
/// triggers wait on the stack. The opponent can answer with Lightning Bolt,
/// so no pass is skipped.
fn sacrifice(state: &mut GameState, me: PlayerId, card: ObjectId, outlet: Outlet) {
    let opponent = me.opponent();
    float(state, opponent, &[(ManaColor::R, 1)]);
    let (caster, name) = match outlet {
        Outlet::Bargain => (me, BARGAIN),
        Outlet::Edict => (opponent, EDICT),
    };
    float(state, caster, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    let spell = hand_card(state, caster, def(name));
    act(state, Action::CastSpell(spell)).unwrap();
    drive(state, |state, decision| match decision {
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&card));
            Some(Action::ChooseCostTarget(card))
        }
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(me))),
        Decision::ChooseEffectTargets { player, .. } => {
            assert_eq!(*player, me);
            Some(Action::ChooseEffectTarget(Target::Object(card)))
        }
        Decision::CastSpellOrPass { .. } if state.objects.get(card).zone == Zone::Graveyard => None,
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("unexpected choice: {other:?}"),
    });
}

/// How many spells and abilities of `source` wait on the stack.
fn waiting(state: &GameState, source: ObjectId) -> usize {
    state
        .stack
        .iter()
        .filter(|item| item.source == source)
        .count()
}

/// Lets what waits on the stack resolve in the game itself, in a saved and
/// reloaded copy, and in every export for both players. `me` must end with
/// `expected` permanents each time.
fn check_permanents(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    me: PlayerId,
    expected: usize,
    label: &str,
) {
    let template = import_template();
    let permanents = |session: &FastActorSessionV1| {
        let state = session.game_state();
        state.players[me.index()].battlefield.len()
    };
    for (game, at) in [(state.clone(), "live"), (reload(state), "saved")] {
        let mut session =
            FastActorSessionV1::import_infoset_with_surface_v1(&template, game, 0, None);
        play(&mut session, Next::Settle, label);
        assert_eq!(permanents(&session), expected, "{label}, {at}");
    }
    for (mode, export) in EXPORT_MODES {
        for viewer in SEATS {
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = match export(&token_input(state, viewer, lists)) {
                Ok(out) => out,
                // A later version may refuse a history with a card that one
                // player couldn't identify. Version 1 never does here.
                Err(ExportErrorV1::Refused { .. }) if mode != "v1" => continue,
                Err(error) => panic!("{at}: {error:?}"),
            };
            let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
            let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
            let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
            play(&mut imported, Next::Settle, &at);
            assert_eq!(permanents(&imported), expected, "{at}");
        }
    }
}

/// Paid as a cost or sacrificed to the opponent's spell, before or after a
/// reload: only the spell itself may wait on the stack.
#[test]
fn issue1633_a_sacrificed_face_down_card_sets_off_nothing() {
    for me in SEATS {
        for outlet in [Outlet::Bargain, Outlet::Edict] {
            let next = match outlet {
                Outlet::Bargain => me,
                Outlet::Edict => me.opponent(),
            };
            for hidden in HIDDEN {
                let (mut live, lists, baloth) = game(me, hidden);
                let card = manifest(&mut live, me, next);
                let saved = reload(&live);
                for (mut state, at) in [(live, "live"), (saved, "saved")] {
                    let label = format!("{me:?}, {outlet:?}, {hidden}, {at}");
                    sacrifice(&mut state, me, card, outlet);
                    assert_eq!(waiting(&state, baloth), 0, "{label}: Baloth Prime");
                    assert_eq!(waiting(&state, card), 0, "{label}: the hidden card");
                    let spells = usize::from(outlet == Outlet::Bargain);
                    assert_eq!(state.stack.len(), spells, "{label}");
                    // Baloth Prime and Abhorrent Oculus. No Beast and no land.
                    check_permanents(&state, &lists, me, 2, &label);
                }
            }
        }
    }
}

/// While it lies face down, the opponent's exports are the same whichever
/// card it is.
#[test]
fn issue1633_the_opponents_exports_do_not_show_the_face_down_card() {
    for me in SEATS {
        let opponent = me.opponent();
        let mut exports = Vec::new();
        for hidden in HIDDEN {
            let (mut state, lists, _) = game(me, hidden);
            manifest(&mut state, me, me);
            exports.push(
                EXPORT_MODES
                    .into_iter()
                    .filter(|(mode, _)| *mode != "v1")
                    .map(|(mode, export)| {
                        let result = export(&token_input(&state, opponent, &lists));
                        (mode, result.map(|out| out.bytes))
                    })
                    .collect::<Vec<_>>(),
            );
        }
        for (other, hidden) in exports.iter().zip(HIDDEN).skip(1) {
            assert!(*other == exports[0], "{me:?}: {hidden} or {}", HIDDEN[0]);
        }
    }
}

/// A land face up is a land, also when Blood Moon has taken its abilities.
/// Baloth Prime makes one Beast for each.
#[test]
fn issue1633_a_face_up_land_still_sets_off_baloth_prime() {
    for me in SEATS {
        for (land, moon) in [("Forest", false), ("Wasteland", true)] {
            let label = format!("{me:?}, {land}");
            let (mut state, lists, baloth) = game(me, "Lightning Bolt");
            let mut paid = None;
            for name in ["Blood Moon", land] {
                if name == "Blood Moon" && !moon {
                    continue;
                }
                let library = &state.players[me.index()].library;
                let card = *library
                    .iter()
                    .find(|id| state.objects.get(**id).card_def == def(name))
                    .unwrap();
                propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change_to_battlefield_under_controller(card, me),
                );
                paid = Some(card);
            }
            let paid = paid.unwrap();
            float(&mut state, me, &[(ManaColor::C, 4)]);
            float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
            act(&mut state, Action::ActivateAbility(baloth, 0)).unwrap();
            drive(&mut state, |_, decision| match decision {
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert!(candidates.contains(&paid));
                    Some(Action::ChooseCostTarget(paid))
                }
                Decision::CastSpellOrPass { .. } => None,
                other => panic!("unexpected choice: {other:?}"),
            });
            assert_eq!(state.objects.get(paid).zone, Zone::Graveyard, "{label}");
            // The ability that was paid for, and the trigger.
            assert_eq!(waiting(&state, baloth), 2, "{label}");
            // Baloth Prime, Abhorrent Oculus and the Beast, and Blood Moon.
            let expected = 3 + usize::from(moon);
            check_permanents(&state, &lists, me, expected, &label);
        }
    }
}

/// Heaped Harvest face up still searches when it is sacrificed.
#[test]
fn issue1633_a_face_up_heaped_harvest_still_triggers() {
    for me in SEATS {
        let (mut state, ..) = game(me, HARVEST);
        let harvest = state.players[me.index()].library[0];
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change_to_battlefield_under_controller(harvest, me),
        );
        // It searches as it enters too. Decline that.
        drive(&mut state, |state, decision| match decision {
            Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => None,
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(state.priority_player, me);
        sacrifice(&mut state, me, harvest, Outlet::Bargain);
        assert_eq!(waiting(&state, harvest), 1, "{me:?}");
        assert_eq!(state.stack.len(), 2, "{me:?}");
    }
}

/// Emrakul makes `me` sacrifice six permanents at once: a Forest, a manifested
/// Forest, a manifested Heaped Harvest and three that aren't lands. All six
/// are chosen before the first one moves. Only the face-up Forest counts.
#[test]
fn issue1633_only_the_face_up_land_of_a_group_sets_off_baloth_prime() {
    const EMRAKUL: &str = "Emrakul, the Aeons Torn";
    const MOON: &str = "Blood Moon";
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let islands = ["Island"; 6];
    // Each Abhorrent Oculus manifests the first of the next two cards.
    let top = ["Forest", "Island", HARVEST, "Island"];
    let mine = [
        &[BALOTH, OCULUS, OCULUS][..],
        &top[..],
        &["Forest", MOON][..],
        &islands[..],
    ]
    .concat();
    let theirs = [&["Lightning Bolt", "Island", EMRAKUL][..], &islands[..]].concat();
    for me in SEATS {
        let opponent = me.opponent();
        let mut lists = [ids(&mine), ids(&theirs)];
        if me == PlayerId::P1 {
            lists.swap(0, 1);
        }
        let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        let library = state.players[me.index()].library.clone();
        let hidden = [library[0], library[2]];
        let [land, moon] = [library[4], library[5]];
        assert_eq!(state.objects.get(hidden[1]).card_def, def(HARVEST));
        assert_eq!(state.objects.get(land).card_def, def("Forest"));
        assert_eq!(state.objects.get(moon).card_def, def(MOON));
        let hand = state.players[me.index()].hand.clone();
        let emrakul = hand_card(&state, opponent, def(EMRAKUL));
        for (card, player) in hand
            .iter()
            .chain([&land, &moon])
            .map(|card| (*card, me))
            .chain([(emrakul, opponent)])
        {
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change_to_battlefield_under_controller(card, player),
            );
        }
        let baloth = *hand
            .iter()
            .find(|id| state.objects.get(**id).card_def == def(BALOTH))
            .unwrap();
        let mut group = hand
            .iter()
            .copied()
            .filter(|card| *card != baloth)
            .collect::<Vec<_>>();
        group.extend([hidden[0], land, hidden[1], moon]);
        assert_eq!(group.len(), 6);
        drive(&mut state, |state, decision| match decision {
            Decision::DeclareAttackers { player, .. } if *player == opponent => {
                Some(Action::DeclareAttackers(vec![emrakul]))
            }
            Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(Vec::new())),
            Decision::OrderTriggers { pending, .. } => {
                Some(Action::OrderTriggers((0..pending.len()).collect()))
            }
            Decision::ChooseEffectTargets {
                source,
                selected_count,
                legal_targets,
                ..
            } => {
                let card = if *source == emrakul {
                    assert!(hidden.iter().all(|card| manifested(state, *card)));
                    group[usize::from(*selected_count)]
                } else {
                    *hidden
                        .iter()
                        .find(|card| legal_targets.contains(&Target::Object(**card)))
                        .unwrap()
                };
                Some(Action::ChooseEffectTarget(Target::Object(card)))
            }
            Decision::CastSpellOrPass { .. } if state.objects.get(land).zone == Zone::Graveyard => {
                None
            }
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        });
        for card in &group {
            assert_eq!(state.objects.get(*card).zone, Zone::Graveyard, "{me:?}");
        }
        assert_eq!(waiting(&state, baloth), 1, "{me:?}: Baloth Prime");
        assert_eq!(waiting(&state, hidden[1]), 0, "{me:?}: the hidden card");
        assert_eq!(state.stack.len(), 1, "{me:?}");
    }
}

/// A Forest that was sacrificed face down comes back face up. It is a land
/// now, so sacrificing it again sets off Baloth Prime.
#[test]
fn issue1633_a_card_that_comes_back_face_up_counts_again() {
    for me in SEATS {
        let (mut state, _, baloth) = game(me, "Forest");
        let card = manifest(&mut state, me, me);
        sacrifice(&mut state, me, card, Outlet::Bargain);
        drive(&mut state, |state, decision| match decision {
            Decision::CastSpellOrPass { player, .. } if state.stack.is_empty() && *player == me => {
                None
            }
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(state.step, Step::Upkeep);
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change_to_battlefield_under_controller(card, me),
        );
        assert!(state.objects.get(card).v4.face_down_v1.is_none());
        float(&mut state, me, &[(ManaColor::C, 4)]);
        act(&mut state, Action::ActivateAbility(baloth, 0)).unwrap();
        drive(&mut state, |_, decision| match decision {
            Decision::ChooseCostTargets { .. } => Some(Action::ChooseCostTarget(card)),
            Decision::CastSpellOrPass { .. } => None,
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(state.objects.get(card).zone, Zone::Graveyard, "{me:?}");
        // The ability that was paid for, and the trigger.
        assert_eq!(waiting(&state, baloth), 2, "{me:?}");
    }
}
