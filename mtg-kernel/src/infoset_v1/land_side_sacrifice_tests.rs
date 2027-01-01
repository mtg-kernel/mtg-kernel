//! A double-faced permanent has only the characteristics of the face that is
//! up (712.6e), and a sacrifice looks back at the permanent as it was
//! (603.10a). So sacrificing one with its land side up sets off Baloth Prime,
//! and with its other side up it doesn't (#1760).
use super::*;
use crate::card_def::{CardType, Subtype, CARD_DEFS};
use crate::event::{log_sacrifice, propose_and_commit_batch};
use crate::policy_observation_v6::tests::put;
use crate::state::{ObjectLinkV4, Step};
use crate::trigger::capture_triggers_without_sba;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const BALOTH: &str = "Baloth Prime";
const WITCH: &str = "Witch Enchanter";
const TRAWLER: &str = "Boggart Trawler";
const SMASHING: &str = "Shatterskull Smashing";
const OJER: &str = "Ojer Axonil, Deepest Might";
const PATHWAY: &str = "Darkbore Pathway";

/// What has changed about the permanent before it is sacrificed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Nothing,
    /// Manifested: it lies face down.
    FaceDown,
    /// Swift Reconfiguration: a Vehicle artifact and nothing else.
    Vehicle,
    /// Oko, Thief of Crowns: an Elk creature and nothing else.
    Elk,
    /// This card is on the battlefield too, and gives lands a land type.
    Beside(&'static str),
}
use Change::{Beside, Elk, FaceDown, Nothing, Vehicle};

/// The card, the face that is up, what has changed, and whether it was a land.
type Row = (&'static str, u8, Change, bool);

const PERMANENTS: [Row; 23] = [
    ("Forest", 0, Nothing, true),
    ("Forest", 0, FaceDown, false),
    (WITCH, 0, Nothing, false),
    (WITCH, 1, Nothing, true),
    (TRAWLER, 0, Nothing, false),
    (TRAWLER, 1, Nothing, true),
    ("Sink into Stupor", 1, Nothing, true),
    ("Bridgeworks Battle", 1, Nothing, true),
    ("Sundering Eruption", 1, Nothing, true),
    (SMASHING, 1, Nothing, true),
    // Its departure already records the face.
    (OJER, 0, Nothing, false),
    (OJER, 1, Nothing, true),
    // A land on both sides.
    (PATHWAY, 0, Nothing, true),
    (PATHWAY, 1, Nothing, true),
    (WITCH, 0, FaceDown, false),
    (WITCH, 0, Vehicle, false),
    (WITCH, 1, Vehicle, false),
    (WITCH, 0, Elk, false),
    (WITCH, 1, Elk, false),
    (WITCH, 0, Beside("Blood Moon"), false),
    (WITCH, 1, Beside("Blood Moon"), true),
    (WITCH, 1, Beside("Yavimaya, Cradle of Growth"), true),
    ("Sink into Stupor", 1, Beside("Blood Moon"), true),
];

fn rows() -> impl Iterator<Item = Row> {
    PERMANENTS
        .into_iter()
        .filter(|(name, ..)| *name != PATHWAY || cfg!(feature = "popular-202612-fixtures"))
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Puts `card` onto the battlefield under `me`'s control, with `face` up.
fn enter(state: &mut GameState, me: PlayerId, card: ObjectId, face: u8, change: Change) {
    let mut entry = if face == 0 {
        ProposedEvent::zone_change_to_battlefield_under_controller(card, me)
    } else {
        ProposedEvent::transformed_battlefield_return(card, face, me)
    };
    if change == FaceDown {
        let ProposedEvent::ZoneChange(entry) = &mut entry else {
            unreachable!("a card enters by a zone change");
        };
        entry.battlefield_manifested_v1 = true;
    }
    propose_and_commit(state, entry);
    let live = state.objects.get(card);
    assert_eq!((live.zone, live.controller), (Zone::Battlefield, me));
    assert_eq!(live.v4.face_index, face);
}

/// Makes `change` happen to `card`, the way the named card stores it.
fn alter(state: &mut GameState, me: PlayerId, card: ObjectId, change: Change) {
    let link = ObjectLinkV4 {
        object: card,
        zone_change_count: state.objects.get(card).zone_change_count,
    };
    let timestamp = engine::next_timestamp(state);
    let aura = match change {
        Nothing => return,
        FaceDown => {
            assert!(state.objects.get(card).v4.face_down_v1.is_some());
            let eternal = state.eternal_v1.get_or_insert_with(Default::default);
            eternal.e7a.manifested.push(link);
            return;
        }
        Elk => {
            state.objects.get_mut(card).v4.effective_subtype_ids = vec![Subtype::Elk.stable_id()];
            let eternal = state.eternal_v1.get_or_insert_with(Default::default);
            eternal.e5a.elks.push((link, timestamp));
            return;
        }
        Beside(name) => {
            let other = put(state, me, name, Zone::Hand);
            enter(state, me, other, 0, Nothing);
            return;
        }
        Vehicle => "Swift Reconfiguration",
    };
    let aura = put(state, me, aura, Zone::Battlefield);
    let live = state.objects.get_mut(aura);
    live.v4.attached_to = Some(link);
    live.v4.layer_timestamp = Some(timestamp);
    state.objects.get_mut(card).attachments.push(aura);
}

/// `me`'s main phase. Both players control a Baloth Prime, and `me` controls
/// the permanent of one row, which `owner` owns. Returns the game, `me`'s
/// Baloth Prime and the permanent.
fn row_game(me: PlayerId, owner: PlayerId, row: Row) -> (GameState, ObjectId, ObjectId) {
    let (name, face, change, land) = row;
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 1760);
    state.step = Step::Main1;
    state.active_player = me;
    state.priority_player = me;
    let baloth = put(&mut state, me, BALOTH, Zone::Battlefield);
    put(&mut state, me.opponent(), BALOTH, Zone::Battlefield);
    let card = put(&mut state, owner, name, Zone::Hand);
    enter(&mut state, me, card, face, change);
    // What its own entry sets off isn't the question here.
    capture_triggers_without_sba(&mut state);
    alter(&mut state, me, card, change);
    assert_eq!(
        engine::object_has_type(&state, card, CardType::Land),
        land,
        "{row:?}: before it is sacrificed"
    );
    (state, baloth, card)
}

/// Records every sacrifice before the first permanent moves, the way an effect
/// does it.
fn sacrifice(state: &mut GameState, cards: &[ObjectId]) {
    for card in cards {
        log_sacrifice(state, *card);
    }
    let moves = cards
        .iter()
        .map(|card| ProposedEvent::zone_change(*card, Zone::Graveyard))
        .collect();
    propose_and_commit_batch(state, moves);
    for card in cards {
        assert_eq!(state.objects.get(*card).zone, Zone::Graveyard);
    }
}

/// One permanent at a time, for both players and both owners, in the running
/// game, in a save from before the sacrifice, and in one from before the
/// triggers are collected. Only what was a land counts, and only for the
/// player who sacrificed it.
#[test]
fn issue1760_only_what_was_a_land_sets_off_baloth_prime() {
    let mut wrong = Vec::new();
    for row in rows() {
        for me in SEATS {
            for owner in SEATS {
                for at in ["live", "saved before", "saved after"] {
                    let (mut state, baloth, card) = row_game(me, owner, row);
                    if at == "saved before" {
                        state = reload(&state);
                    }
                    sacrifice(&mut state, &[card]);
                    if at == "saved after" {
                        state = reload(&state);
                    }
                    let sources = capture_triggers_without_sba(&mut state)
                        .into_iter()
                        .map(|trigger| trigger.source)
                        .filter(|source| state.objects.get(*source).name == BALOTH)
                        .collect::<Vec<_>>();
                    let expected = if row.3 { vec![baloth] } else { Vec::new() };
                    if sources != expected {
                        wrong.push(format!("{row:?}, {me:?}, owner {owner:?}, {at}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Every card with a land on its back only is one of the rows above. Thousand
/// Moons Smithy is the exception: no side of it has a subtype, so the sacrifice
/// doesn't tell which one was up. A new card has to be added here.
#[test]
fn issue1760_every_card_with_a_land_on_its_back_is_covered() {
    let mut seen = 0;
    for def in CARD_DEFS.iter() {
        let back = def.types_for_face(1).contains(&CardType::Land);
        if back && !def.has_type(CardType::Land) && def.name != "Thousand Moons Smithy" {
            let row = (def.name, 1, Nothing, true);
            assert!(PERMANENTS.contains(&row), "{}", def.name);
            seen += 1;
        }
    }
    assert_eq!(seen, 7);
}

/// The game's history says which face left for a few cards only. Naming it
/// for more cards would change the history and the hash of every game in which
/// one of them leaves the battlefield.
#[test]
fn issue1760_the_history_of_a_sacrifice_stays_the_same() {
    for row in rows() {
        let (mut state, _, card) = row_game(PlayerId::P0, PlayerId::P0, row);
        sacrifice(&mut state, &[card]);
        let faces = state
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, CommittedEvent::LeftBattlefieldFaceV1 { .. }))
            .count();
        let expected = usize::from(row.0 == OJER && row.1 == 1);
        assert_eq!(faces, expected, "{row:?}");
    }
}

/// Emrakul makes `me` sacrifice six permanents at once: two double-faced cards
/// with each side up once, the land side of a card the opponent owns, and a
/// Forest. All six are chosen before the first one moves. Baloth Prime counts
/// four lands, and the opponent's Baloth Prime counts none.
#[test]
fn issue1760_a_mixed_group_counts_each_land_once() {
    const EMRAKUL: &str = "Emrakul, the Aeons Torn";
    let def = |name: &str| card_id_by_name(name).unwrap();
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let mine = [
        &[BALOTH, WITCH, WITCH, TRAWLER, TRAWLER, "Forest"][..],
        &["Island"; 6][..],
    ]
    .concat();
    // An export fills the opponent's unknown hand with the first cards of their
    // list in definition order. Lightning Bolt must be one of them, so that no
    // pass is skipped.
    let theirs = [
        &["Lightning Bolt", "Island", EMRAKUL, SMASHING, BALOTH][..],
        &["Mountain"; 6][..],
    ]
    .concat();
    for me in SEATS {
        let opponent = me.opponent();
        let mut lists = [ids(&mine), ids(&theirs)];
        if me == PlayerId::P1 {
            lists.swap(0, 1);
        }
        let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        let cards = |player: PlayerId, name: &str| {
            let player = &state.players[player.index()];
            let found = player.hand.iter().chain(&player.library).copied();
            found
                .filter(|id| state.objects.get(*id).card_def == def(name))
                .collect::<Vec<_>>()
        };
        let baloth = cards(me, BALOTH)[0];
        let their_baloth = cards(opponent, BALOTH)[0];
        let emrakul = cards(opponent, EMRAKUL)[0];
        let forest = cards(me, "Forest")[0];
        let (witches, trawlers) = (cards(me, WITCH), cards(me, TRAWLER));
        let smashing = cards(opponent, SMASHING)[0];
        // The land sides lie between the others, in the order of the choices.
        let group = [
            (witches[0], 0),
            (witches[1], 1),
            (forest, 0),
            (trawlers[0], 1),
            (trawlers[1], 0),
            (smashing, 1),
        ];
        enter(&mut state, opponent, emrakul, 0, Nothing);
        enter(&mut state, opponent, their_baloth, 0, Nothing);
        enter(&mut state, me, baloth, 0, Nothing);
        for (card, face) in group {
            enter(&mut state, me, card, face, Nothing);
        }
        let mut done = false;
        for _ in 0..120 {
            let action = match advance_until_decision(&mut state) {
                Decision::DeclareAttackers { player, .. } if player == opponent => {
                    Action::DeclareAttackers(vec![emrakul])
                }
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                // Boggart Trawler exiles `me`'s graveyard, which is empty.
                Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(me)),
                Decision::ChooseEffectTargets {
                    source,
                    selected_count,
                    ..
                } => {
                    assert_eq!(source, emrakul);
                    let (card, _) = group[usize::from(selected_count)];
                    Action::ChooseEffectTarget(Target::Object(card))
                }
                Decision::CastSpellOrPass { .. }
                    if state.objects.get(forest).zone == Zone::Graveyard =>
                {
                    done = true;
                    break;
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                other => panic!("unexpected choice: {other:?}"),
            };
            act(&mut state, action).unwrap();
        }
        assert!(done, "{me:?}: Emrakul never attacked");
        for (card, _) in group {
            assert_eq!(state.objects.get(card).zone, Zone::Graveyard, "{me:?}");
        }
        let waiting = |source: ObjectId| {
            state
                .stack
                .iter()
                .filter(|row| row.source == source)
                .count()
        };
        assert_eq!(waiting(their_baloth), 0, "{me:?}: the opponent's");
        assert_eq!(waiting(baloth), 4, "{me:?}: Baloth Prime");
        assert_eq!(state.stack.len(), 4, "{me:?}");

        // Each ability makes a Beast in the game itself, in a save and in every
        // export for both players.
        float(&mut state, opponent, &[(ManaColor::R, 1)]);
        let template = import_template();
        let permanents = |session: &FastActorSessionV1| {
            let state = session.game_state();
            state.players[me.index()].battlefield.len()
        };
        for (game, at) in [(state.clone(), "live"), (reload(&state), "saved")] {
            let mut session =
                FastActorSessionV1::import_infoset_with_surface_v1(&template, game, 0, None);
            play(&mut session, Next::Settle, at);
            assert_eq!(permanents(&session), 5, "{me:?}, {at}");
        }
        for (mode, export) in EXPORT_MODES {
            for viewer in SEATS {
                let at = format!("{me:?}, {mode}, {viewer:?}");
                let out = match export(&token_input(&state, viewer, &lists)) {
                    Ok(out) => out,
                    // Only a later version may refuse this history.
                    Err(ExportErrorV1::Refused { .. }) if mode != "v1" => continue,
                    Err(error) => panic!("{at}: {error:?}"),
                };
                let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                play(&mut imported, Next::Settle, &at);
                assert_eq!(permanents(&imported), 5, "{at}");
            }
        }
    }
}
