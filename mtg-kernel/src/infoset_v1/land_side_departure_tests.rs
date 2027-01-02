//! If Titania, Protector of Argoth sees the land side of a double-faced card go
//! to a graveyard, the history notes which face left (#1823). Such a game still
//! exports as it did without that note.
use super::*;
use crate::event::{propose_and_commit, ProposedEvent};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const TITANIA: &str = "Titania, Protector of Argoth";
const WITCH: &str = "Witch Enchanter";

/// `me`'s main phase, right after the land side of `me`'s Witch Enchanter went to
/// the graveyard. `watcher` controls a Titania. Returns the game, both lists and
/// Witch Enchanter.
fn game(me: PlayerId, watcher: PlayerId) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let def = |name: &str| card_id_by_name(name).unwrap();
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let mut lists = [
        ids(&[&[TITANIA, WITCH][..], &["Forest"; 8][..]].concat()),
        ids(&[&[TITANIA, "Lightning Bolt"][..], &["Mountain"; 8][..]].concat()),
    ];
    if me == PlayerId::P1 {
        lists.swap(0, 1);
    }
    let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
    let card = |state: &GameState, player: PlayerId, name: &str| {
        let player = &state.players[player.index()];
        let mut cards = player.hand.iter().chain(&player.library).copied();
        cards
            .find(|id| state.objects.get(*id).card_def == def(name))
            .unwrap()
    };
    let titania = card(&state, watcher, TITANIA);
    let witch = card(&state, me, WITCH);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change_to_battlefield_under_controller(titania, watcher),
    );
    propose_and_commit(
        &mut state,
        ProposedEvent::transformed_battlefield_return(witch, 1, me),
    );
    settle(&mut state);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(witch, Zone::Graveyard),
    );
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    assert_eq!(state.stack.len(), usize::from(me == watcher), "{me:?}");
    (state, lists, witch)
}

/// The permanents whose face the game's history names as they left.
fn noted(state: &GameState) -> Vec<(ObjectId, u32)> {
    let history = state.engine.event_history.iter();
    history
        .filter_map(|event| match *event {
            CommittedEvent::LeftBattlefieldFaceV1 {
                object,
                zone_change_count,
                ..
            } => Some((object, zone_change_count)),
            _ => None,
        })
        .collect()
}

/// Passes until the stack is empty.
fn settle(state: &mut GameState) {
    for _ in 0..16 {
        let decision = advance_until_decision(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        if state.stack.is_empty() {
            return;
        }
        act(state, Action::Pass).unwrap();
    }
    panic!("the stack never emptied");
}

/// While her ability waits, each export that the game gives makes one Elemental
/// when it is played on.
#[test]
fn issue1823_an_export_with_titanias_trigger_makes_the_elemental() {
    let template = import_template();
    for me in SEATS {
        let (state, lists, witch) = game(me, me);
        assert_eq!(noted(&state).len(), 1, "{me:?}");
        assert_eq!(noted(&state)[0].0, witch, "{me:?}");
        for viewer in SEATS {
            let mut exported = 0;
            for (mode, export) in EXPORT_MODES {
                let at = format!("{me:?}, {mode}, {viewer:?}");
                let out = match export(&token_input(&state, viewer, &lists)) {
                    Ok(out) => out,
                    Err(ExportErrorV1::Refused { .. }) => continue,
                    Err(error) => panic!("{at}: {error:?}"),
                };
                exported += 1;
                assert_eq!(noted(&out.state).len(), 1, "{at}: the note is exported");
                let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                play(&mut imported, Next::Settle, &at);
                let battlefield = &imported.game_state().players[me.index()].battlefield;
                assert_eq!(battlefield.len(), 2, "{at}: Titania and one Elemental");
            }
            assert!(exported > 0, "{me:?}, {viewer:?}: no version exports");
        }
    }
}

/// The note names a card that can go back to a hidden zone. Each version then
/// exports or refuses the game as it does if only the opponent has a Titania,
/// which leaves no note. Once Titania's trigger has resolved, the note is
/// history. Even in a public graveyard the card has a new identity.
#[test]
fn issue1823_the_note_of_a_land_side_refuses_no_export() {
    for me in SEATS {
        for to in [Zone::Graveyard, Zone::Hand, Zone::Library] {
            let [noted, plain] = [me, me.opponent()].map(|watcher| {
                let (mut state, lists, witch) = game(me, watcher);
                settle(&mut state);
                if to != Zone::Graveyard {
                    propose_and_commit(&mut state, ProposedEvent::zone_change(witch, to));
                    settle(&mut state);
                }
                if to == Zone::Library {
                    state.shuffle_library(me).unwrap();
                }
                let expected = usize::from(watcher == me);
                assert_eq!(noted(&state).len(), expected, "{me:?}, {to:?}");
                SEATS.map(|viewer| {
                    EXPORT_MODES.map(|(mode, export)| {
                        let at = format!("{me:?}, {to:?}, {mode}, {viewer:?}");
                        let Ok(out) = export(&token_input(&state, viewer, &lists)) else {
                            return false;
                        };
                        if to == Zone::Graveyard {
                            let current = super::copied_permanent::number(&out, witch).unwrap();
                            assert_eq!(out.state.objects.get(current).zone, to, "{at}");
                        }
                        let notes = noted(&out.state);
                        assert_eq!(notes.len(), expected, "{at}");
                        for (object, zone_change_count) in notes {
                            let zone = out.state.objects.get(object).zone;
                            assert!(
                                matches!(out.handles[object.0 as usize], HandleV1::H { .. }),
                                "{at}"
                            );
                            assert_eq!((zone, zone_change_count), (Zone::Command, 0), "{at}");
                        }
                        true
                    })
                })
            });
            assert_eq!(noted, plain, "{me:?}, {to:?}");
            assert!(noted.iter().flatten().any(|ok| *ok), "{me:?}, {to:?}");
        }
    }
}
