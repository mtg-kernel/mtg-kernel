//! Phyrexian Metamorph entered the battlefield without being cast (#1729).
//! For the rest of the game the engine proves the record of that copy against
//! the event history again at every step, so an export has to keep the record
//! and its events together.
use super::copied_permanent::{
    activate, cast, cast_free, check, check_alike, check_lost, check_records, deal, def,
    pass_turns, put, reply, settle, shown, with_loaded_games, BLUE, BOTH, NAMED, SAHEELI, THREE,
};
use super::life_payment::in_hand;
use super::*;
use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::{self, JournalV1};
use crate::infoset_v1::export::R1_UNREAD_DEPARTURE_DETAIL;
use crate::state::Step;

const METAMORPH: &str = "Phyrexian Metamorph";
const ELVES: &str = "Llanowar Elves";
const MAGE: &str = "Meddling Mage";
const PETAL: &str = "Lotus Petal";
const MOX: &str = "Mox Emerald";
const SHOW: &str = "Show and Tell";

/// What puts the card onto the battlefield: a spell from the hand, a
/// spell from the graveyard, an activated and a triggered ability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    ShowAndTell,
    Reanimate,
    Welder,
    AnimateDead,
}

const ROUTES: [Route; 4] = [
    Route::ShowAndTell,
    Route::Reanimate,
    Route::Welder,
    Route::AnimateDead,
];

impl Route {
    fn card(self) -> &'static str {
        match self {
            Route::ShowAndTell => SHOW,
            Route::Reanimate => "Reanimate",
            Route::Welder => "Goblin Welder",
            Route::AnimateDead => "Animate Dead",
        }
    }
}

/// The card has entered, and the opponent controls Llanowar Elves.
struct Entered {
    state: GameState,
    lists: [Vec<u16>; 2],
    card: ObjectId,
    producer: ObjectId,
    donor: ObjectId,
    petal: ObjectId,
}

/// `route` puts `own` onto the battlefield for `me`, and a Metamorph
/// copies the opponent's Llanowar Elves. Then `me` casts Lotus Petal,
/// for the reason in [`cast_free`].
fn enter(route: Route, me: PlayerId, own: &str) -> Entered {
    let mine = [own, route.card(), PETAL, MOX, SAHEELI];
    let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", ELVES]);
    let [card, producer, petal, mox] =
        [own, route.card(), PETAL, MOX].map(|name| in_hand(&state, me, name));
    let donor = in_hand(&state, me.opponent(), ELVES);
    put(&mut state, donor, Zone::Battlefield);
    if route != Route::ShowAndTell {
        put(&mut state, card, Zone::Graveyard);
    }
    let black = [(ManaColor::B, 1), (ManaColor::C, 1)];
    match route {
        Route::ShowAndTell => cast(&mut state, me, producer, &THREE, &[card, donor]),
        Route::Reanimate => cast(&mut state, me, producer, &black[..1], &[card, donor]),
        Route::AnimateDead => cast(&mut state, me, producer, &black, &[card, donor]),
        Route::Welder => {
            put(&mut state, producer, Zone::Battlefield);
            put(&mut state, mox, Zone::Battlefield);
            pass_turns(&mut state, 2, &[]);
            activate(&mut state, me, producer, &[], &[donor, mox, card]);
        }
    }
    assert_eq!(state.objects.get(card).zone, Zone::Battlefield, "{route:?}");
    let now = if own == METAMORPH { ELVES } else { own };
    assert_eq!(shown(&state, card), now, "{route:?}");
    cast_free(&mut state, me, PETAL);
    Entered {
        state,
        lists,
        card,
        producer,
        donor,
        petal,
    }
}

/// The card just entered, two turns later, and after it, the card that
/// it copied or the card that put it there went somewhere else.
fn positions(route: Route, entered: &Entered) -> Vec<(&'static str, GameState)> {
    let start = &entered.state;
    let me = start.objects.get(entered.card).owner;
    let mut later = start.clone();
    pass_turns(&mut later, 2, &[]);
    let mut games = vec![("entered", start.clone()), ("two turns later", later)];
    let mut moves = vec![
        ("in a graveyard", entered.card, Zone::Graveyard),
        ("in a hand", entered.card, Zone::Hand),
        ("its original in a hand", entered.donor, Zone::Hand),
    ];
    // Without Animate Dead the card would leave as well.
    if route != Route::AnimateDead {
        moves.push(("its producer in a hand", entered.producer, Zone::Hand));
    }
    for (label, object, zone) in moves {
        let mut moved = start.clone();
        put(&mut moved, object, zone);
        games.push((label, moved));
    }
    for (_, game) in &mut games {
        settle(game, &[]);
        // The opponent keeps a response, so that no pass is forced.
        float(game, me.opponent(), &[(ManaColor::R, 1)]);
    }
    games
}

/// In versions 2 to 4 both players get an export of every position. A
/// failure lists every refusal.
fn assert_exported(games: &[(&str, GameState)], lists: &[Vec<u16>; 2], label: &str) {
    let mut refused = Vec::new();
    for (position, state) in games {
        for (mode, export) in &EXPORT_MODES[1..] {
            for viewer in BOTH {
                if let Err(error) = export(&token_input(state, viewer, lists)) {
                    refused.push(format!("{position}, {mode}, {viewer:?}: {error:?}"));
                }
            }
        }
    }
    assert!(refused.is_empty(), "{label}:\n{}", refused.join("\n"));
}

/// Every version refuses `state` for both players because of a name
/// that was or can be chosen for a Meddling Mage.
fn assert_no_export(state: &GameState, lists: &[Vec<u16>; 2], label: &str) {
    for (mode, export) in EXPORT_MODES {
        for viewer in BOTH {
            assert_export_refused(
                export(&token_input(state, viewer, lists)),
                RefusalCodeV1::R3,
                NAMED,
                &format!("{label}, {mode}, {viewer:?}"),
            );
        }
    }
}

/// Both players get every export of every position, and each export
/// plays on like the original game. [`check_records`] only knows how a
/// cast Metamorph is recorded after it has left.
fn check_route(route: Route) {
    for me in BOTH {
        let entered = enter(route, me, METAMORPH);
        let games = positions(route, &entered);
        let label = format!("{route:?}, {me:?}");
        assert_exported(&games, &entered.lists, &label);
        for (position, state) in &games {
            let at = format!("{label}, {position}");
            let left = matches!(*position, "in a graveyard" | "in a hand");
            let now = if left { METAMORPH } else { ELVES };
            assert_eq!(shown(state, entered.card), now, "{at}");
            check(state, &entered.lists, &at, Next::Turns(2));
            if !left {
                check_records(state, &entered.lists, &at, entered.card, def(METAMORPH));
            }
        }
    }
}

#[test]
fn issue1729_a_metamorph_from_show_and_tell_exports_and_resumes() {
    check_route(Route::ShowAndTell);
}

#[test]
fn issue1729_a_reanimated_metamorph_exports_and_resumes() {
    check_route(Route::Reanimate);
}

#[test]
fn issue1729_a_metamorph_from_goblin_welder_exports_and_resumes() {
    check_route(Route::Welder);
}

#[test]
fn issue1729_a_metamorph_from_animate_dead_exports_and_resumes() {
    check_route(Route::AnimateDead);
}

/// A card that puts the Metamorph onto the battlefield, the zone from
/// which it does, and the mana for it.
type Producer<'a> = (&'a str, Zone, &'a [(ManaColor, u8)]);

/// `producer` puts a Metamorph onto the battlefield for `me`, and it
/// copies the opponent's Sol Ring. Then `me` casts Lotus Petal.
/// Returns the game, the decklists and the Metamorph.
fn enter_by(producer: Producer, me: PlayerId) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let (name, from, mana) = producer;
    let mine = [METAMORPH, name, PETAL, MOX, ELVES];
    let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", "Sol Ring", ELVES]);
    let [card, source, _, mox, elves] = mine.map(|name| in_hand(&state, me, name));
    let [donor, theirs] = ["Sol Ring", ELVES].map(|name| in_hand(&state, me.opponent(), name));
    put(&mut state, donor, Zone::Battlefield);
    if from != Zone::Hand {
        put(&mut state, card, from);
    }
    let mut goal = turns_begun(&state);
    float(&mut state, me, mana);
    match name {
        // The opponent has more creatures in the next upkeep of `me`.
        "Oath of Druids" => {
            put(&mut state, theirs, Zone::Battlefield);
            put(&mut state, source, Zone::Battlefield);
            goal += 2;
        }
        "Recurring Nightmare" => {
            put(&mut state, elves, Zone::Battlefield);
            put(&mut state, source, Zone::Battlefield);
            act(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        }
        _ => {
            if name == "Tinker" {
                put(&mut state, mox, Zone::Battlefield);
            }
            act(&mut state, Action::CastSpell(source)).unwrap();
        }
    }
    let picks = [card, mox, elves, donor];
    for _ in 0..200 {
        let decision = advance_until_decision(&mut state);
        let there =
            turns_begun(&state) >= goal && state.step == Step::Main1 && state.stack.is_empty();
        let action = match &decision {
            Decision::CastSpellOrPass { .. } if there => break,
            Decision::ChooseCostTargets { candidates, .. } => {
                let paid = picks.iter().find(|&id| candidates.contains(id));
                Action::ChooseCostTarget(*paid.unwrap())
            }
            // Oath of Druids reveals, and the cost for Flash is paid.
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            other => reply(other, &picks),
        };
        act(&mut state, action).unwrap();
    }
    assert_eq!(state.objects.get(card).zone, Zone::Battlefield, "{name}");
    assert_eq!(shown(&state, card), "Sol Ring", "{name}");
    cast_free(&mut state, me, PETAL);
    float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
    (state, lists, card)
}

/// The game of [`enter_by`] exports, and each export plays on for two
/// turns. Some of these cards make the Metamorph leave by then.
fn check_producers(producers: &[Producer]) {
    for &producer in producers {
        for me in BOTH {
            let (state, lists, card) = enter_by(producer, me);
            let at = format!("{}, {me:?}", producer.0);
            let known = [("entered", state)];
            assert_exported(&known, &lists, &at);
            let [(_, state)] = known;
            check(&state, &lists, &at, Next::Turns(2));
            check_records(&state, &lists, &at, card, def(METAMORPH));
        }
    }
}

#[test]
fn issue1729_a_metamorph_from_the_other_spells_exports_and_resumes() {
    let two: &[(ManaColor, u8)] = &[(ManaColor::B, 1), (ManaColor::C, 1)];
    let three: &[(ManaColor, u8)] = &[(ManaColor::B, 1), (ManaColor::C, 2)];
    let five: &[(ManaColor, u8)] = &[(ManaColor::R, 1), (ManaColor::C, 4)];
    check_producers(&[
        ("Exhume", Zone::Graveyard, two),
        ("Shallow Grave", Zone::Graveyard, two),
        ("Corpse Dance", Zone::Graveyard, three),
        ("Flash", Zone::Hand, &BLUE[..]),
        ("Through the Breach", Zone::Hand, five),
        ("Tinker", Zone::Library, &THREE[..]),
    ]);
}

#[test]
fn issue1729_a_metamorph_from_the_other_abilities_exports_and_resumes() {
    check_producers(&[
        ("Recurring Nightmare", Zone::Graveyard, &[]),
        ("Oath of Druids", Zone::Library, &[]),
    ]);
}

/// A reanimated Metamorph enters as a copy of Mox Diamond, and its
/// owner discards a land for it. Later the Metamorph leaves, or the
/// land goes back to the hand.
#[test]
fn issue1729_a_metamorph_as_mox_diamond_exports_and_resumes() {
    let diamond = "Mox Diamond";
    for me in BOTH {
        let mine = [METAMORPH, "Reanimate", PETAL];
        let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", diamond]);
        let [card, spell, _] = mine.map(|name| in_hand(&state, me, name));
        let donor = in_hand(&state, me.opponent(), diamond);
        pass_turns(&mut state, 1, &[]);
        // `reply` discards the first land for each of them.
        cast(&mut state, me.opponent(), donor, &[], &[]);
        assert_eq!(state.objects.get(donor).zone, Zone::Battlefield);
        pass_turns(&mut state, 1, &[]);
        put(&mut state, card, Zone::Graveyard);
        let mana = [(ManaColor::B, 1)];
        cast(&mut state, me, spell, &mana, &[card, donor]);
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        assert_eq!(shown(&state, card), diamond);
        cast_free(&mut state, me, PETAL);
        let mut discarded = state.players[me.index()].graveyard.iter();
        let land = discarded.find(|&&id| shown(&state, id) == "Forest");
        let land = *land.unwrap();
        let mut games = vec![("entered", state.clone())];
        for (label, object, zone) in [
            ("in a graveyard", card, Zone::Graveyard),
            ("the land in a hand", land, Zone::Hand),
        ] {
            let mut moved = state.clone();
            put(&mut moved, object, zone);
            games.push((label, moved));
        }
        for (_, game) in &mut games {
            settle(game, &[]);
            float(game, me.opponent(), &[(ManaColor::R, 1)]);
        }
        assert_exported(&games, &lists, &format!("{me:?}"));
        for (position, state) in &games {
            let at = format!("{me:?}, {position}");
            check(state, &lists, &at, Next::Turns(2));
        }
    }
}

/// The same positions with a card that copies nothing. After Goblin
/// Welder and Animate Dead such exports can stop too (#1728).
#[test]
fn issue1729_another_card_put_there_exports_and_resumes() {
    for route in [Route::ShowAndTell, Route::Reanimate] {
        for me in BOTH {
            let entered = enter(route, me, "Myr Enforcer");
            let label = format!("Myr Enforcer, {route:?}, {me:?}");
            for (position, state) in &positions(route, &entered) {
                let at = format!("{label}, {position}");
                check_exports(state, &entered.lists, &at, Next::Turns(2), |mode, _| {
                    mode != EXPORT_MODES[0].0
                });
            }
        }
    }
}

/// In the original game and in every export, Saheeli turns Lotus Petal
/// into a copy of the Metamorph, which is Llanowar Elves by then. In a
/// graveyard the Metamorph is itself again.
#[test]
fn issue1729_a_later_copy_of_the_metamorph_works_in_every_export() {
    for route in ROUTES {
        for me in BOTH {
            let entered = enter(route, me, METAMORPH);
            let Entered { card, petal, .. } = entered;
            let mut state = entered.state;
            let saheeli = in_hand(&state, me, SAHEELI);
            let mana = [(ManaColor::U, 2), (ManaColor::C, 1)];
            cast(&mut state, me, saheeli, &mana, &[]);
            let label = format!("{route:?}, {me:?}");
            let known = [("before the copy", state)];
            assert_exported(&known, &entered.lists, &label);
            let [(_, state)] = known;
            let objects = [saheeli, petal, card];
            let games = with_loaded_games(&state, &entered.lists, &label, objects);
            for (at, mut game, [saheeli, petal, card]) in games {
                activate(&mut game, me, saheeli, &[], &[petal, card]);
                assert_eq!(shown(&game, petal), ELVES, "{at}");
                put(&mut game, card, Zone::Graveyard);
                assert_eq!(shown(&game, card), METAMORPH, "{at}");
                pass_turns(&mut game, 1, &[]);
                assert_eq!(shown(&game, petal), PETAL, "{at}");
            }
        }
    }
}

/// Two games that look the same to a viewer export the same bytes. The
/// opponent does not learn which of two Metamorphs Show and Tell put onto the
/// battlefield, or how often it had moved. The owner learns nothing of the
/// opponent's cards. Once one of two equal Metamorphs is back in the hand, the
/// opponent's exports refuse all of these games in the same words.
#[test]
fn issue1729_the_metamorph_shows_neither_player_a_hidden_card() {
    for me in BOTH {
        let both = [METAMORPH, METAMORPH, PETAL, SHOW, SHOW];
        let one = [METAMORPH, SHOW, PETAL, "Forest", SHOW, METAMORPH];
        let moved = [METAMORPH, PETAL, MOX, SHOW, SHOW];
        let unmoved = [PETAL, METAMORPH, MOX, SHOW, SHOW];
        let theirs = ["Lightning Bolt", ELVES, "Swamp", "Mountain", "Plains"];
        let others = [
            "Island",
            ELVES,
            "Mountain",
            "Island",
            "Swamp",
            "Lightning Bolt",
            "Plains",
        ];
        let lists = deal(me, &both, &theirs).1;
        let single = deal(me, &moved, &theirs).1;
        // The first card goes back into the library and is drawn again.
        // `first` and `second` say whether that card is the one that enters,
        // and the one that enters later.
        let world = |mine: &[&str], theirs: &[&str], first: bool, second: bool| {
            let (mut state, _) = deal(me, mine, theirs);
            let redrawn = state.players[me.index()].hand[0];
            put(&mut state, redrawn, Zone::Library);
            propose_and_commit(&mut state, ProposedEvent::draw(me));
            assert_eq!(state.objects.get(redrawn).zone, Zone::Hand);
            let donor = in_hand(&state, me.opponent(), ELVES);
            put(&mut state, donor, Zone::Battlefield);
            let show = |state: &mut GameState, is_redrawn: bool| -> ObjectId {
                let card = *state.players[me.index()]
                    .hand
                    .iter()
                    .find(|&&id| shown(state, id) == METAMORPH && (id == redrawn) == is_redrawn)
                    .unwrap();
                let spell = in_hand(state, me, SHOW);
                cast(state, me, spell, &THREE, &[card, donor]);
                assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
                assert_eq!(shown(state, card), ELVES);
                card
            };
            let card = show(&mut state, first);
            let mut seen = vec![("entered", state.clone())];
            put(&mut state, card, Zone::Hand);
            settle(&mut state, &[]);
            cast_free(&mut state, me, PETAL);
            seen.push(("back in hand", state.clone()));
            pass_turns(&mut state, 2, &[]);
            show(&mut state, second);
            seen.push(("entered again", state));
            seen
        };
        let same_to_opponent = vec![
            world(&both, &theirs, false, false),
            world(&both, &theirs, false, true),
            world(&both, &theirs, true, false),
            world(&both, &theirs, true, true),
            world(&one, &theirs, true, true),
        ];
        let same_with_one_card = vec![
            world(&moved, &theirs, true, true),
            world(&unmoved, &theirs, false, false),
        ];
        let same_to_me = vec![
            world(&moved, &theirs, true, true),
            world(&moved, &others, true, true),
        ];
        for (viewer, lists, worlds, equal) in [
            (me.opponent(), &lists, same_to_opponent, true),
            (me.opponent(), &single, same_with_one_card, false),
            (me, &single, same_to_me, false),
        ] {
            for (position, (when, _)) in worlds[0].iter().enumerate() {
                let games: Vec<_> = worlds.iter().map(|world| &world[position].1).collect();
                let label = format!("{when}, owner {me:?}");
                if equal && *when != "entered" {
                    check_lost(&games, lists, viewer, &label);
                } else if *when == "entered again" {
                    // The second Show and Tell's payment names its spell on
                    // the stack. Without a decision between the two casts
                    // their departures are in one batch. Split them at the
                    // intervening priority before comparing the exports.
                    for (mode, export) in &EXPORT_MODES[1..] {
                        let at = format!("{label}, {mode}, {viewer:?}");
                        let mut bytes = worlds.iter().map(|world| {
                            let mut input = token_input(&world[position].1, viewer, lists);
                            assert_export_refused(
                                export(&input),
                                RefusalCodeV1::R1,
                                crate::infoset_v1::export::R1_SAME_NAME_BATCH_DETAIL,
                                &at,
                            );
                            let between = &world[1].1;
                            let marks = [(
                                between.engine.event_history.len(),
                                between.observation_journal.notes().len(),
                            )];
                            input.marks = Some(&marks);
                            export(&input)
                                .unwrap_or_else(|error| panic!("{at}: {error:?}"))
                                .bytes
                        });
                        let first = bytes.next().unwrap();
                        assert!(bytes.all(|other| other == first), "{at}: unequal exports");
                    }
                } else {
                    check_alike(&games, lists, viewer, &label);
                }
            }
        }
    }
}

/// Goblin Welder trades Mox Emerald for the Metamorph, which copies that very
/// Mox. The original leaves just before the copy enters.
#[test]
fn issue1729_a_copy_of_the_traded_artifact_exports_and_resumes() {
    for me in BOTH {
        let mine = [METAMORPH, "Goblin Welder", MOX, PETAL];
        let (mut state, lists) = deal(me, &mine, &["Lightning Bolt"]);
        let [card, welder, mox, _] = mine.map(|name| in_hand(&state, me, name));
        put(&mut state, card, Zone::Graveyard);
        put(&mut state, welder, Zone::Battlefield);
        put(&mut state, mox, Zone::Battlefield);
        pass_turns(&mut state, 2, &[]);
        activate(&mut state, me, welder, &[], &[mox, card]);
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        assert_eq!(state.objects.get(mox).zone, Zone::Graveyard);
        assert_eq!(shown(&state, card), MOX);
        cast_free(&mut state, me, PETAL);
        let mut games = vec![("entered", state.clone())];
        for (label, object, zone) in [
            ("its original in a hand", mox, Zone::Hand),
            ("in a graveyard", card, Zone::Graveyard),
        ] {
            let mut moved = state.clone();
            put(&mut moved, object, zone);
            games.push((label, moved));
        }
        for (_, game) in &mut games {
            settle(game, &[]);
            float(game, me.opponent(), &[(ManaColor::R, 1)]);
        }
        assert_exported(&games, &lists, &format!("{me:?}"));
        for (position, state) in &games {
            check(
                state,
                &lists,
                &format!("{me:?}, {position}"),
                Next::Turns(2),
            );
        }
    }
}

/// A stand-in for a card that the viewer has lost never says how often that
/// card had moved. Only the copied card's own departure counts, for a viewer
/// who doesn't see where it went.
#[test]
fn issue1729_only_the_departure_of_the_copied_card_counts() {
    for route in ROUTES {
        for me in BOTH {
            let entered = enter(route, me, METAMORPH);
            for (position, state) in &positions(route, &entered) {
                for &(mode, export) in &EXPORT_MODES[1..] {
                    for viewer in BOTH {
                        let at = format!("{route:?}, {me:?}, {position}, {mode}, {viewer:?}");
                        let out = export(&token_input(state, viewer, &entered.lists))
                            .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                        let mut moved = Vec::new();
                        for (id, card) in out.state.objects.iter() {
                            let handle = &out.handles[id.0 as usize];
                            if matches!(handle, HandleV1::H { .. }) && card.zone_change_count != 0 {
                                assert_eq!(card.zone_change_count, 1, "{at}");
                                moved.push(shown(&out.state, id));
                            }
                        }
                        let lost = *position == "its original in a hand" && viewer == me;
                        let expected: &[&str] = if lost { &[ELVES] } else { &[] };
                        assert_eq!(moved, expected, "{at}");
                    }
                }
            }
        }
    }
}

/// A second Metamorph copies the first one, and neither was cast. Then the
/// first one leaves. For a viewer who sees where it went, the export plays on.
/// For another viewer it may refuse, but it never stops the game.
#[test]
fn issue1729_a_copy_of_an_uncast_metamorph_never_stops_an_export() {
    for me in BOTH {
        let mine = [METAMORPH, "Reanimate", "Reanimate", PETAL];
        let theirs = ["Lightning Bolt", ELVES, METAMORPH];
        let (mut state, lists) = deal(me, &mine, &theirs);
        let first = in_hand(&state, me, METAMORPH);
        let [donor, second] = [ELVES, METAMORPH].map(|name| in_hand(&state, me.opponent(), name));
        put(&mut state, donor, Zone::Battlefield);
        put(&mut state, first, Zone::Graveyard);
        put(&mut state, second, Zone::Graveyard);
        for (card, copied) in [(first, donor), (second, first)] {
            let spell = in_hand(&state, me, "Reanimate");
            cast(&mut state, me, spell, &[(ManaColor::B, 1)], &[card, copied]);
            assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
            assert_eq!(shown(&state, card), ELVES);
            let mut history = state.engine.event_history.iter().rev();
            let recorded = history.find_map(|event| match event {
                CommittedEvent::MeddlingMageEntryV1 { journal } => match &**journal {
                    JournalV1::MetamorphCopied { copy, .. } => Some(copy.copied.source),
                    _ => None,
                },
                _ => None,
            });
            assert_eq!(recorded, Some(copied));
        }
        cast_free(&mut state, me, PETAL);
        let mut games = vec![("both stay", state.clone())];
        for (label, zone) in [
            ("the first in a graveyard", Zone::Graveyard),
            ("the first in a hand", Zone::Hand),
        ] {
            let mut moved = state.clone();
            put(&mut moved, first, zone);
            games.push((label, moved));
        }
        for (position, state) in &mut games {
            settle(state, &[]);
            float(state, me.opponent(), &[(ManaColor::R, 1)]);
            for &(mode, export) in &EXPORT_MODES[1..] {
                for viewer in BOTH {
                    let at = format!("{me:?}, {position}, {mode}, {viewer:?}");
                    let hidden = *position == "the first in a hand" && viewer != me;
                    match export(&token_input(state, viewer, &lists)) {
                        Err(error) => {
                            let error = format!("{error:?}");
                            let words = "would not authenticate after the import";
                            assert!(hidden && error.contains(words), "{at}: {error}");
                        }
                        Ok(_) => {
                            check_exports(state, &lists, &at, Next::Turns(2), |name, player| {
                                name == mode && player == viewer
                            })
                        }
                    }
                }
            }
        }
    }
}

fn open_copy(game: &mut GameState, me: PlayerId, route: Route, joint: bool) {
    let card = in_hand(game, me, METAMORPH);
    let spell = in_hand(game, me, route.card());
    let donor = in_hand(game, me.opponent(), ELVES);
    put(game, donor, Zone::Battlefield);
    if route == Route::Reanimate {
        put(game, card, Zone::Graveyard);
        float(game, me, &[(ManaColor::B, 1)]);
    } else {
        float(game, me, &THREE);
    }
    let mut picks = vec![card];
    if joint {
        picks.push(in_hand(game, me.opponent(), "Sol Ring"));
    }
    act(game, Action::CastSpell(spell)).unwrap();
    for _ in 0..20 {
        let decision = advance_until_decision(game);
        if matches!(&decision, Decision::ChooseEffectTargets { source, .. } if *source == card) {
            return;
        }
        act(game, reply(&decision, &picks)).unwrap();
    }
    panic!("no Metamorph choice");
}

/// Both players see the entrants at the copy choice. Neither sees
/// the other player's earlier hand menu or the remaining cards.
#[test]
fn issue1729_the_open_copy_choice_plays_on_for_both_viewers() {
    for me in BOTH {
        for (route, joint) in [
            (Route::ShowAndTell, false),
            (Route::ShowAndTell, true),
            (Route::Reanimate, false),
        ] {
            let mine = [METAMORPH, route.card()];
            let theirs = ["Lightning Bolt", ELVES, "Sol Ring"];
            let (mut state, lists) = deal(me, &mine, &theirs);
            open_copy(&mut state, me, route, joint);
            let play = |mut game: GameState, at: &str| {
                assert!(crate::flat_policy_v6::copy_entry_admitted_v1(&game), "{at}");
                let choice = advance_until_decision(&mut game);
                let Decision::ChooseEffectTargets {
                    player,
                    source,
                    legal_targets,
                    ..
                } = choice
                else {
                    panic!("{at}: {choice:?}");
                };
                assert_eq!(player, me, "{at}");
                assert_eq!(shown(&game, source), METAMORPH, "{at}");
                let [Target::Object(donor)] = legal_targets[..] else {
                    panic!("{at}: {legal_targets:?}");
                };
                assert_eq!(shown(&game, donor), ELVES, "{at}");
                act(&mut game, Action::ChooseEffectTarget(Target::Object(donor))).unwrap();
                settle(&mut game, &[]);
                assert_eq!(game.objects.get(source).zone, Zone::Battlefield, "{at}");
                assert_eq!(shown(&game, source), ELVES, "{at}");
                let mut other = game.players[me.opponent().index()].battlefield.iter();
                assert_eq!(other.any(|&id| shown(&game, id) == "Sol Ring"), joint);
            };
            play(state.clone(), "original");
            for viewer in BOTH {
                for (mode, export) in EXPORT_MODES {
                    let at = format!("{route:?}, {joint}, {me:?}, {viewer:?}, {mode}");
                    let out = export(&token_input(&state, viewer, &lists));
                    if mode == "v1" {
                        assert_export_refused(out, RefusalCodeV1::R3, NAMED, &at);
                        continue;
                    }
                    let out = out.unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let loaded = super::super::timestamps::imported(&out, viewer, &at);
                    if mode == "reveal_v4" && route == Route::ShowAndTell {
                        check_public_entrants(&loaded, viewer, me, joint);
                    }
                    play(loaded, &at);
                }
            }
            super::copied_permanent::check_hidden_land_swap(me, &mine, &theirs, |game| {
                open_copy(game, me, route, joint);
            });
        }
    }
}

/// The public selection gives exactly one name per entrant. Even a
/// genuine card in the remaining hand is no part of that reveal.
fn check_public_entrants(game: &GameState, viewer: PlayerId, me: PlayerId, joint: bool) {
    use crate::infoset_v1::payload::validate_reveal_knowledge_v4;
    for owner in BOTH {
        let rows = game.known_hand_cards(owner.opponent(), owner);
        let names: Vec<_> = rows.iter().map(|row| shown(game, row.object)).collect();
        if owner == me {
            assert_eq!(names, [METAMORPH]);
        } else if joint {
            assert_eq!(names, ["Sol Ring"]);
        } else {
            assert!(names.is_empty());
        }
    }
    let mut altered = game.clone();
    let land = if viewer == me { "Forest" } else { "Island" };
    let card = in_hand(game, viewer, land);
    altered
        .reveal_hand_card(viewer.opponent(), viewer, card)
        .unwrap();
    assert!(validate_reveal_knowledge_v4(&altered, viewer).is_err());
}

/// A name chosen for a Meddling Mage has no place in an export yet.
/// That is so for the card itself, and for a reanimated Metamorph that
/// copies it.
#[test]
fn issue1729_a_name_for_meddling_mage_is_still_refused() {
    fn settle_names(state: &mut GameState, picks: &[ObjectId]) {
        for _ in 0..40 {
            let decision = advance_until_decision(state);
            let action = match &decision {
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
                Decision::ChooseMeddlingMageNameV1 { .. } => Action::ChooseEffectOption(0),
                other => reply(other, picks),
            };
            act(state, action).unwrap();
        }
        panic!("the name was never chosen");
    }
    for me in BOTH {
        let mine = [MAGE, METAMORPH, "Reanimate"];
        let (mut state, lists) = deal(me, &mine, &["Lightning Bolt"]);
        let [mage, card, spell] = mine.map(|name| in_hand(&state, me, name));
        float(&mut state, me, &[(ManaColor::W, 1), (ManaColor::U, 1)]);
        act(&mut state, Action::CastSpell(mage)).unwrap();
        settle_names(&mut state, &[]);
        assert_eq!(state.objects.get(mage).zone, Zone::Battlefield);
        assert_no_export(&state, &lists, &format!("a Mage, {me:?}"));
        put(&mut state, card, Zone::Graveyard);
        float(&mut state, me, &[(ManaColor::B, 1)]);
        act(&mut state, Action::CastSpell(spell)).unwrap();
        settle_names(&mut state, &[card, mage]);
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        assert_eq!(shown(&state, card), MAGE);
        put(&mut state, mage, Zone::Graveyard);
        assert_no_export(&state, &lists, &format!("a copied Mage, {me:?}"));
    }
}

/// The card that a reanimated Metamorph copied goes to the opponent's hand
/// while Flash asks. A stand-in takes its place in the record of the copy. No
/// trigger can read that one, so `me` gets no export if a trigger of the card
/// still waits (#1731). Its owner still knows it. As in the test of #1731 with
/// a lost permanent, the test moves the card itself.
#[test]
fn issue1731_a_lost_original_is_refused_only_if_its_trigger_waits() {
    let relic = "Cryogen Relic";
    for me in BOTH {
        for original in [relic, ELVES] {
            let mine = [METAMORPH, "Reanimate", "Flash", "Thraben Inspector"];
            let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", original]);
            let [card, reanimate, flash, inspector] = mine.map(|name| in_hand(&state, me, name));
            let donor = in_hand(&state, me.opponent(), original);
            put(&mut state, donor, Zone::Battlefield);
            settle(&mut state, &[]);
            put(&mut state, card, Zone::Graveyard);
            let black = [(ManaColor::B, 1)];
            cast(&mut state, me, reanimate, &black, &[card, donor]);
            assert_eq!(shown(&state, card), original);

            float(&mut state, me, &BLUE);
            act(&mut state, Action::CastSpell(flash)).unwrap();
            loop {
                let decision = advance_until_decision(&mut state);
                if state.objects.get(inspector).zone == Zone::Battlefield {
                    assert!(matches!(decision, Decision::ChooseEffectOption { .. }));
                    break;
                }
                act(&mut state, reply(&decision, &[inspector])).unwrap();
            }
            float(&mut state, me, &[(ManaColor::W, 1)]);
            put(&mut state, donor, Zone::Hand);

            let label = format!("{original} in the hand, {me:?}");
            let waits = original == relic;
            check_exports(
                &state,
                &lists,
                &label,
                Next::Through(None),
                |mode, viewer| mode != "v1" && (viewer != me || !waits),
            );
            for (mode, export) in EXPORT_MODES[1..].iter().filter(|_| waits) {
                assert_export_refused(
                    export(&token_input(&state, me, &lists)),
                    RefusalCodeV1::R1,
                    R1_UNREAD_DEPARTURE_DETAIL,
                    &format!("{label}, {mode}"),
                );
            }
        }
    }
}

/// Flash puts a Metamorph onto the battlefield as a copy of the opponent's
/// Thraben Inspector, and `me` has to choose whether they pay for it. The
/// trigger of the copy still waits (#1731). Every later export keeps both the
/// record of the copy and the trigger, so `me` investigates in each of them.
#[test]
fn issue1731_a_metamorph_from_flash_keeps_the_trigger_of_its_copy() {
    let inspector = "Thraben Inspector";
    for me in BOTH {
        let mine = [METAMORPH, "Flash"];
        let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", inspector]);
        let [card, flash] = mine.map(|name| in_hand(&state, me, name));
        let donor = in_hand(&state, me.opponent(), inspector);
        put(&mut state, donor, Zone::Battlefield);
        settle(&mut state, &[]);
        float(&mut state, me, &BLUE);
        act(&mut state, Action::CastSpell(flash)).unwrap();
        loop {
            let decision = advance_until_decision(&mut state);
            if state.objects.get(card).zone == Zone::Battlefield {
                assert!(matches!(decision, Decision::ChooseEffectOption { .. }));
                break;
            }
            act(&mut state, reply(&decision, &[card, donor])).unwrap();
        }
        assert_eq!(shown(&state, card), inspector);
        float(&mut state, me, &[(ManaColor::W, 1)]);

        let label = format!("Flash, {me:?}");
        for (option, stays) in [(0, 1), (1, 0)] {
            let mut played = Vec::new();
            for (at, mut game, _) in with_loaded_games(&state, &lists, &label, [card]) {
                act(&mut game, Action::ChooseEffectOption(option)).unwrap();
                settle(&mut game, &[]);
                let count = |name: &str| {
                    let cards = game.players[me.index()].battlefield.iter();
                    cards.filter(|&&id| shown(&game, id) == name).count()
                };
                let seen = [count("Clue Token"), count(inspector)];
                assert_eq!(seen, [1, stays], "{at}, option {option}");
                played.push((at, public_outcome(&game)));
            }
            for (at, outcome) in &played {
                assert_eq!(*outcome, played[0].1, "{at}, option {option}");
            }
        }
        check(&state, &lists, &label, Next::Through(None));
    }
}

/// The opponent destroys a reanimated Metamorph that is a copy of Cryogen Relic
/// with Assassin's Trophy, and `me` has to choose whether they search for a
/// land. The trigger for leaving still waits (#1731). It needs what the
/// Metamorph was a copy of, and so does the record of the copy (#1729). In
/// every export `me` draws the card.
#[test]
fn issue1731_a_destroyed_uncast_metamorph_triggers_as_its_copy() {
    let [relic, trophy] = ["Cryogen Relic", "Assassin's Trophy"];
    for me in BOTH {
        let opponent = me.opponent();
        let mine = [METAMORPH, "Reanimate"];
        let (mut state, lists) = deal(me, &mine, &["Lightning Bolt", relic, trophy]);
        let [card, reanimate] = mine.map(|name| in_hand(&state, me, name));
        let [donor, trophy] = [relic, trophy].map(|name| in_hand(&state, opponent, name));
        put(&mut state, donor, Zone::Battlefield);
        settle(&mut state, &[]);
        put(&mut state, card, Zone::Graveyard);
        let black = [(ManaColor::B, 1)];
        cast(&mut state, me, reanimate, &black, &[card, donor]);
        assert_eq!(shown(&state, card), relic);
        pass_turns(&mut state, 1, &[]);

        let mana = [(ManaColor::B, 1), (ManaColor::G, 1)];
        float(&mut state, opponent, &mana);
        act(&mut state, Action::CastSpell(trophy)).unwrap();
        loop {
            let decision = advance_until_decision(&mut state);
            if state.objects.get(card).zone == Zone::Graveyard {
                assert!(
                    matches!(decision, Decision::ChooseEffectOption { player, .. }
                    if player == me)
                );
                break;
            }
            act(&mut state, reply(&decision, &[card])).unwrap();
        }
        let mut unread = state.engine.event_log.iter();
        assert!(unread.any(|event| matches!(event,
            CommittedEvent::ZoneChange { object, .. } if *object == card)));

        let label = format!("Assassin's Trophy on the copy, {me:?}");
        let hand = |game: &GameState| game.players[me.index()].hand.len();
        for (at, mut game, _) in with_loaded_games(&state, &lists, &label, [card]) {
            let before = hand(&game);
            act(&mut game, Action::ChooseEffectOption(0)).unwrap();
            settle(&mut game, &[]);
            assert_eq!(hand(&game), before + 1, "{at}");
        }
        check(&state, &lists, &label, Next::Through(None));
    }
}

/// The Metamorph's record names the first Forest. After it goes to hand,
/// the opponent sees a Forest played and sacrificed, but cannot tell which.
#[test]
fn issue1729_an_animated_forest_and_its_twin_leave_together() {
    check_forest_twins("Nissa, Who Shakes the World");
    check_forest_twins("Mycosynth Lattice");
}

fn check_forest_twins(source: &str) {
    let animated = source == "Nissa, Who Shakes the World";
    for owner in BOTH {
        let viewer = owner.opponent();
        let mine = [source, "Forest", "Forest"];
        let (mut state, lists) = deal(owner, &mine, &[METAMORPH, "Reanimate", PETAL]);
        let hand = &state.players[owner.index()].hand;
        let [first, other] = [hand[1], hand[2]];
        let spell = in_hand(&state, owner, source);
        act(&mut state, Action::PlayLand(first)).unwrap();
        settle(&mut state, &[]);
        if animated {
            let mana = [(ManaColor::G, 2), (ManaColor::C, 3)];
            cast(&mut state, owner, spell, &mana, &[]);
            activate(&mut state, owner, spell, &[], &[first]);
            assert_eq!(state.objects.get(first).counters.plus1_plus1, 3);
        } else {
            cast(&mut state, owner, spell, &[(ManaColor::C, 6)], &[]);
        }
        pass_turns(&mut state, 1, &[]);
        let card = in_hand(&state, viewer, METAMORPH);
        let spell = in_hand(&state, viewer, "Reanimate");
        put(&mut state, card, Zone::Graveyard);
        cast(
            &mut state,
            viewer,
            spell,
            &[(ManaColor::B, 1)],
            &[card, first],
        );
        assert_eq!(shown(&state, card), "Forest");
        cast_free(&mut state, viewer, PETAL);
        put(&mut state, first, Zone::Hand);
        settle(&mut state, &[]);
        // The viewer can still play a land. Keep this decision as a control.
        assert_eq!(state.priority_player, viewer);
        let marks = [(
            state.engine.event_history.len(),
            state.observation_journal.notes().len(),
        )];
        pass_turns(&mut state, 1, &[]);
        let games = [first, other].map(|land| {
            let mut game = state.clone();
            act(&mut game, Action::PlayLand(land)).unwrap();
            settle(&mut game, &[]);
            crate::event::log_sacrifice(&mut game, land);
            put(&mut game, land, Zone::Graveyard);
            settle(&mut game, &[]);
            meddling_mage_entry::validate_retained(&game).unwrap();
            game
        });
        for (mode, export) in EXPORT_MODES {
            let at = format!("{source}, {owner:?}, {mode}");
            let mut bytes = Vec::new();
            for game in &games {
                let mut input = token_input(game, viewer, &lists);
                if mode == "v1" {
                    assert_export_refused(export(&input), RefusalCodeV1::R3, NAMED, &at);
                    input.marks = Some(&marks);
                    assert_export_refused(export(&input), RefusalCodeV1::R3, NAMED, &at);
                    continue;
                }
                assert_export_refused(
                    export(&input),
                    RefusalCodeV1::R1,
                    crate::infoset_v1::export::R1_SAME_NAME_BATCH_DETAIL,
                    &at,
                );
                input.marks = Some(&marks);
                let out = export(&input);
                if animated {
                    // Nissa's target and the departed donor have separate
                    // history handles. Lattice needs no such target link.
                    let detail = concat!(
                        "the record of an ability would not authenticate after the import: ",
                        "Metamorph copy lost its actual producer or entry"
                    );
                    assert_export_refused(out, RefusalCodeV1::R2, detail, &at);
                } else {
                    bytes.push(out.unwrap_or_else(|e| panic!("{at}: {e:?}")).bytes);
                }
            }
            if !animated && mode != "v1" {
                assert!(
                    bytes[0] == bytes[1],
                    "{at}: unequal exports across decisions"
                );
            }
        }
    }
}
