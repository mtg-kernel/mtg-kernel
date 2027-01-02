//! Exports of games whose saved rows name a card by something that has already
//! happened: a discard, a chosen name, a Class level, a cast. Most rows are of
//! no use once the card is hidden again, and no export may tell the opponent
//! which hidden card one of them means.
use super::copied_permanent::{
    activate, cast, cast_explosives, cast_free, check_alike, deal, pass_turns, put, reply,
    reply_until, settle, shown, with_loaded_games, BOTH,
};
use super::life_payment::in_hand;
use super::*;

const LOOTING: &str = "Faithless Looting";
const BOLT: &str = "Lightning Bolt";
const RED: [(ManaColor, u8); 1] = [(ManaColor::R, 1)];
const ONE: [(ManaColor, u8); 1] = [(ManaColor::C, 1)];
const TWO: [(ManaColor, u8); 1] = [(ManaColor::C, 2)];
const RING: &str = "Sol Ring";
const ELVES: &str = "Llanowar Elves";
const NURSE: &str = "Night Nurse, Healer of Heroes";
const COPTER: &str = "Smuggler's Copter";
const SAGA: &str = "Urza's Saga";
const EXPLOSIVES: &str = "Engineered Explosives";
const TALENT: &str = "Stormchaser's Talent";
/// Version 1 has no rule for a row without names. Some games have several.
const UNNAMED: &str = "an unregistered tuple holds an object and numbers under ";
const DISCARD_DETAIL: &str =
    "an unregistered tuple holds an object and numbers under `resolution_effect_discards`";
pub(super) const WITHDRAWN_DETAIL: &str =
    "a withdrawn cast makes the history of equal cards ambiguous";

/// Replies until a player has priority and the stack is empty. A choice of
/// cards or targets takes the first of `picks` that it offers.
fn resolve(state: &mut GameState, picks: &[ObjectId]) {
    for _ in 0..200 {
        let decision = advance_until_decision(state);
        let offered = |cards: &[ObjectId]| -> Vec<ObjectId> {
            let picks = picks.iter().copied();
            picks.filter(|pick| cards.contains(pick)).collect()
        };
        let action = match &decision {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::Discard { count, choices, .. } => {
                let mut cards = offered(choices);
                cards.truncate(*count as usize);
                assert_eq!(cards.len(), *count as usize, "{choices:?}");
                Action::Discard(cards)
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                Action::ChooseCostTarget(offered(candidates)[0])
            }
            other => reply(other, picks),
        };
        act(state, action).unwrap();
    }
    panic!("the stack never emptied");
}

/// The cards called `name` in the hand of `player`.
fn all_in_hand(state: &GameState, player: PlayerId, name: &str) -> Vec<ObjectId> {
    let hand = state.players[player.index()].hand.iter().copied();
    hand.filter(|&id| shown(state, id) == name).collect()
}

/// Every export after version 1 works for both players and plays on like the
/// original. Version 1 refuses, and its reason begins with `detail`.
fn check_later_versions(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    detail: &str,
    next: Next,
) {
    for viewer in BOTH {
        match export_v1_default(&token_input(state, viewer, lists)) {
            Err(ExportErrorV1::Refused {
                code: RefusalCodeV1::R2,
                detail: found,
            }) if found.starts_with(detail) => {}
            other => {
                let other = other.map(|out| out.sha256);
                panic!("{label}, v1, {viewer:?}: {other:?}");
            }
        }
    }
    check_exports(state, lists, label, next, |mode, _| mode != "v1");
}

/// The rows of discarded cards in `state`, as they are saved.
fn discard_rows(state: &GameState) -> &[(PlayerId, usize, ObjectId)] {
    match &state.eternal_v1 {
        Some(saved) => &saved.s1b.resolution_effect_discards,
        None => &[],
    }
}

/// Each exported row still matches its zone change in the history, and it
/// names `hidden`, a card the opponent of `me` can't follow, as a stand-in.
fn check_discard_rows(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    label: &str,
    me: PlayerId,
    hidden: &[ObjectId],
) {
    let rows = discard_rows(state);
    assert!(!rows.is_empty(), "{label}");
    for &(mode, export) in &EXPORT_MODES[1..] {
        for viewer in BOTH {
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = export(&token_input(state, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let shown_rows = discard_rows(&out.state);
            assert_eq!(shown_rows.len(), rows.len(), "{at}");
            for (&(player, place, card), &(was_player, was_place, was)) in
                shown_rows.iter().zip(rows)
            {
                assert_eq!((player, place), (was_player, was_place), "{at}");
                let event = &out.state.engine.event_history[place];
                assert!(
                    matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Hand, .. }
                        if *object == card),
                    "{at}: {event:?}"
                );
                if viewer != me && hidden.contains(&was) {
                    let handle = &out.handles[card.0 as usize];
                    assert!(matches!(handle, HandleV1::H { .. }), "{at}: {handle:?}");
                }
            }
        }
    }
}

/// Faithless Looting, a discard spell, cycling and Force of Will each write
/// rows that last until the next turn. Both players' exports work at once, and
/// they play on past the end of the turn.
#[test]
fn issue1730_a_discard_or_a_card_exiled_as_a_cost_exports() {
    for me in BOTH {
        let opponent = me.opponent();
        for play in [LOOTING, "Hymn to Tourach", "Unearth", "Force of Will"] {
            let mine = [play, BOLT, "Sol Ring", "Swamp", "Swamp"];
            let (mut state, lists) = match play {
                "Force of Will" => deal(me, &["Sol Ring"], &[play, "Brainstorm", BOLT]),
                _ => deal(me, &mine, &[BOLT, "Sol Ring"]),
            };
            let label = format!("{play}, {me:?}");
            let expected = match play {
                LOOTING => {
                    let picks = [BOLT, "Sol Ring"].map(|name| in_hand(&state, me, name));
                    float(&mut state, me, &RED);
                    let spell = in_hand(&state, me, play);
                    act(&mut state, Action::CastSpell(spell)).unwrap();
                    resolve(&mut state, &picks);
                    2
                }
                "Hymn to Tourach" => {
                    float(&mut state, me, &[(ManaColor::B, 2)]);
                    let spell = in_hand(&state, me, play);
                    act(&mut state, Action::CastSpell(spell)).unwrap();
                    advance_until_decision(&mut state);
                    act(&mut state, Action::ChooseTarget(Target::Player(opponent))).unwrap();
                    resolve(&mut state, &[]);
                    2
                }
                "Unearth" => {
                    let card = in_hand(&state, me, play);
                    activate(&mut state, me, card, &TWO, &[]);
                    1
                }
                _ => {
                    let ring = in_hand(&state, me, "Sol Ring");
                    let [force, pitched] =
                        [play, "Brainstorm"].map(|name| in_hand(&state, opponent, name));
                    float(&mut state, me, &ONE);
                    act(&mut state, Action::CastSpell(ring)).unwrap();
                    advance_until_decision(&mut state);
                    act(&mut state, Action::Pass).unwrap();
                    advance_until_decision(&mut state);
                    act(&mut state, Action::CastSpell(force)).unwrap();
                    while !matches!(
                        advance_until_decision(&mut state),
                        Decision::CastSpellOrPass { .. }
                    ) {
                        let decision = advance_until_decision(&mut state);
                        let action = match &decision {
                            Decision::ChooseCastMode { .. } => {
                                Action::ChooseCastMode(engine::CastMode::Alternative)
                            }
                            Decision::ChooseCostTargets { .. } => Action::ChooseCostTarget(pitched),
                            other => reply(other, &[ring]),
                        };
                        act(&mut state, action).unwrap();
                    }
                    assert_eq!(state.objects.get(pitched).zone, Zone::Exile);
                    // The opponent keeps a response, so that no pass is forced.
                    float(&mut state, opponent, &RED);
                    let at = format!("{label}, waiting");
                    check_later_versions(&state, &lists, &at, DISCARD_DETAIL, Next::Settle);
                    float(&mut state, opponent, &[(ManaColor::R, 0)]);
                    resolve(&mut state, &[]);
                    assert_eq!(state.objects.get(ring).zone, Zone::Graveyard);
                    1
                }
            };
            assert_eq!(discard_rows(&state).len(), expected, "{label}");
            check_discard_rows(&state, &lists, &label, me, &[]);
            check_later_versions(&state, &lists, &label, DISCARD_DETAIL, Next::Priority);
            check_later_versions(&state, &lists, &label, DISCARD_DETAIL, Next::Turns(2));
        }
    }
}

/// One of two equal cards is discarded and goes back to the hand in the same
/// turn. Then one of the two is cast. The opponent can't tell which one it is,
/// so their exports are the same, and the row names a stand-in.
#[test]
fn issue1730_a_discarded_card_that_is_back_in_the_hand_stays_hidden() {
    let mine = [LOOTING, BOLT, BOLT, "Regrowth", "Sol Ring", "Lotus Petal"];
    for me in BOTH {
        let lists = deal(me, &mine, &[]).1;
        let [mut same, mut other] = [0, 1].map(|_| {
            let (mut state, _) = deal(me, &mine, &[]);
            let discarded = all_in_hand(&state, me, BOLT)[0];
            let ring = in_hand(&state, me, "Sol Ring");
            float(&mut state, me, &RED);
            let looting = in_hand(&state, me, LOOTING);
            act(&mut state, Action::CastSpell(looting)).unwrap();
            resolve(&mut state, &[discarded, ring]);
            let green = [(ManaColor::G, 1), (ManaColor::C, 1)];
            let regrowth = in_hand(&state, me, "Regrowth");
            cast(&mut state, me, regrowth, &green, &[discarded]);
            assert_eq!(state.objects.get(discarded).zone, Zone::Hand);
            state
        });
        let label = format!("{me:?}, back in the hand");
        let bolts = all_in_hand(&same, me, BOLT);
        assert_eq!(bolts.len(), 2);
        let discarded = bolts
            .iter()
            .copied()
            .find(|id| discard_rows(&same).iter().any(|row| row.2 == *id))
            .unwrap();
        let equal = bolts.into_iter().find(|&id| id != discarded).unwrap();
        check_discard_rows(&same, &lists, &label, me, &[discarded]);
        check_later_versions(&same, &lists, &label, DISCARD_DETAIL, Next::Turns(1));
        for (state, bolt) in [(&mut same, discarded), (&mut other, equal)] {
            float(state, me, &RED);
            act(state, Action::CastSpell(bolt)).unwrap();
            advance_until_decision(state);
            act(state, Action::ChooseTarget(Target::Player(me.opponent()))).unwrap();
            resolve(state, &[]);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
        }
        let label = format!("{me:?}, one is cast");
        check_recast([&same, &other], &lists, me, &label, None);
        for state in [&mut same, &mut other] {
            cast_free(state, me, "Lotus Petal");
        }
        check_discard_rows(&same, &lists, &label, me, &[discarded]);
        check_discard_rows(&other, &lists, &label, me, &[discarded]);
        same_for_the_opponent([&same, &other], &lists, me, &label);
        for state in [&same, &other] {
            check_later_versions(state, &lists, &label, DISCARD_DETAIL, Next::Turns(1));
        }
    }
}

/// The payment of the last spell still names the stack incarnation of a
/// revealed card. Before another spell replaces that payment, the opponent
/// must get identical bytes or the same refusal whichever copy was cast.
fn check_recast(
    games: [&GameState; 2],
    lists: &[Vec<u16>; 2],
    me: PlayerId,
    label: &str,
    between: Option<&GameState>,
) {
    for (mode, export) in EXPORT_MODES {
        let [one, two] =
            games.map(|game| export(&token_input(game, me.opponent(), lists)).map(|out| out.bytes));
        assert!(
            one == two,
            "{label}, {mode}: the opponent can tell, {:?} vs {:?}",
            one.as_ref().err(),
            two.as_ref().err()
        );
        if let Some(at) = between.filter(|_| mode == "reveal_v4") {
            let batch = crate::infoset_v1::export::R1_SAME_NAME_BATCH_DETAIL;
            assert!(
                matches!(&one, Err(ExportErrorV1::Refused { code: RefusalCodeV1::R1, detail }) if detail == batch),
                "{label}, {mode}: expected a batch refusal, got {:?}",
                one.err()
            );
            let marks = [(
                at.engine.event_history.len(),
                at.observation_journal.notes().len(),
            )];
            let [a, b] = games.map(|game| {
                let mut input = token_input(game, me.opponent(), lists);
                input.marks = Some(&marks);
                export(&input)
                    .unwrap_or_else(|error| panic!("{label}, {mode}: {error:?}"))
                    .bytes
            });
            assert!(
                a == b,
                "{label}, {mode}: unequal exports with a decision between casts"
            );
            continue;
        }
        if let Err(error) = one {
            let reveal = crate::infoset_v1::export::R1_SAME_NAME_HAND_REVEAL_DETAIL;
            assert!(
                matches!(&error, ExportErrorV1::Refused { code: RefusalCodeV1::R1, detail } if detail == reveal)
                    || matches!(&error, ExportErrorV1::Refused { code: RefusalCodeV1::R2, detail }
                        if mode == "v1" && detail == DISCARD_DETAIL && !discard_rows(games[0]).is_empty()),
                "{label}, {mode}: {error:?}"
            );
        }
    }
}

/// The opponent of `me` can't tell the two games apart: each version gives
/// them the same bytes, or refuses both games in the same words.
fn same_for_the_opponent(games: [&GameState; 2], lists: &[Vec<u16>; 2], me: PlayerId, label: &str) {
    for (mode, export) in EXPORT_MODES {
        let [one, two] = games.map(|state| {
            let out = export(&token_input(state, me.opponent(), lists));
            out.map(|out| out.bytes)
        });
        assert!(one == two, "{label}, {mode}: the opponent can tell");
        if mode != "v1" {
            assert!(one.is_ok(), "{label}, {mode}: {:?}", one.err());
        }
    }
}

/// How many rows the saved game holds in the list at `path`.
fn rows_at(state: &GameState, path: &str) -> usize {
    let saved = serde_json::to_value(state).unwrap();
    let rows = saved.pointer(path).and_then(serde_json::Value::as_array);
    rows.map_or(0, Vec::len)
}

/// Puts the `name` in the hand of `player` onto the battlefield.
fn enter(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card = in_hand(state, player, name);
    put(state, card, Zone::Battlefield);
    settle(state, &[]);
    card
}

/// `me` uses `card`, so that the game saves a row about it: they level up
/// Stormchaser's Talent or crew Smuggler's Copter. Any other card is put into
/// the graveyard, and Night Nurse returns it to the hand.
fn use_card(state: &mut GameState, me: PlayerId, card: ObjectId) {
    match shown(state, card) {
        TALENT => {
            let bolt = in_hand(state, me, BOLT);
            put(state, bolt, Zone::Graveyard);
            put(state, card, Zone::Battlefield);
            settle(state, &[]);
            let mana = [(ManaColor::U, 1), (ManaColor::C, 3)];
            activate(state, me, card, &mana, &[bolt]);
            assert_eq!(state.objects.get(bolt).zone, Zone::Hand);
        }
        COPTER => {
            let elves = enter(state, me, ELVES);
            put(state, card, Zone::Battlefield);
            settle(state, &[]);
            activate(state, me, card, &[], &[elves]);
            assert!(state.objects.get(elves).tapped);
        }
        _ => {
            put(state, card, Zone::Graveyard);
            let nurse = in_hand(state, me, NURSE);
            put(state, nurse, Zone::Battlefield);
            settle(state, &[card]);
            assert_eq!(state.objects.get(card).zone, Zone::Hand);
        }
    }
}

/// The cards that [`use_card`] needs for `name`, and the lists that get a row.
fn hand_and_lists(name: &'static str) -> (Vec<&'static str>, &'static [&'static str]) {
    match name {
        TALENT => (vec![name, BOLT], &["/standard_v1/class_levels"]),
        COPTER => (
            vec![name, ELVES],
            &["/standard_v1/crewed_creatures", "/standard_v1/crew_members"],
        ),
        _ => (vec![name, NURSE], &["/eternal_v1/c6b/graveyard_entries"]),
    }
}

/// Stormchaser's Talent at level 2, a crewed Smuggler's Copter, and a card that
/// Night Nurse returned each leave a row with a card and numbers. Both players'
/// exports work with the row, also once its card is back in the hand, where the
/// opponent can't follow it.
#[test]
fn issue1732_a_level_a_crew_or_a_graveyard_entry_exports() {
    for me in BOTH {
        for name in [TALENT, COPTER, RING] {
            let (mine, paths) = hand_and_lists(name);
            let (mut state, lists) = deal(me, &mine, &[BOLT]);
            let label = format!("{name}, {me:?}");
            let card = in_hand(&state, me, name);
            use_card(&mut state, me, card);
            for path in paths {
                assert_eq!(rows_at(&state, path), 1, "{label}, {path}");
            }
            check_later_versions(&state, &lists, &label, UNNAMED, Next::Priority);
            check_later_versions(&state, &lists, &label, UNNAMED, Next::Turns(2));
            if state.objects.get(card).zone != Zone::Hand {
                put(&mut state, card, Zone::Hand);
                settle(&mut state, &[]);
                assert_eq!(rows_at(&state, paths[0]), 1, "{label}");
                let label = format!("{label}, back in the hand");
                check_later_versions(&state, &lists, &label, UNNAMED, Next::Turns(2));
            }
        }
    }
}

/// `me` holds two equal cards, and the game has a row about one of them. Then
/// one of the two is on the battlefield. The opponent can't tell which one, so
/// their exports are the same.
#[test]
fn issue1732_a_row_does_not_tell_which_of_two_equal_cards_it_means() {
    for me in BOTH {
        for name in [TALENT, COPTER, RING] {
            let (mut mine, paths) = hand_and_lists(name);
            mine.push(name);
            let lists = deal(me, &mine, &[BOLT]).1;
            let label = format!("{name}, {me:?}");
            let games = [0, 1].map(|second| {
                let (mut state, _) = deal(me, &mine, &[BOLT]);
                let equal = all_in_hand(&state, me, name);
                assert_eq!(equal.len(), 2, "{label}");
                use_card(&mut state, me, equal[0]);
                if state.objects.get(equal[0]).zone != Zone::Hand {
                    put(&mut state, equal[0], Zone::Hand);
                    settle(&mut state, &[]);
                }
                put(&mut state, equal[second], Zone::Battlefield);
                settle(&mut state, &[]);
                assert_eq!(rows_at(&state, paths[0]), 1, "{label}");
                state
            });
            same_for_the_opponent(games.each_ref(), &lists, me, &label);
            for state in &games {
                check_later_versions(state, &lists, &label, UNNAMED, Next::Turns(2));
            }
        }
    }
}

fn retrace_petal(state: &mut GameState, me: PlayerId) -> ObjectId {
    enter(state, me, "Six");
    let petal = in_hand(state, me, "Lotus Petal");
    put(state, petal, Zone::Graveyard);
    let land = in_hand(state, me, "Forest");
    act(state, Action::CastSpell(petal)).unwrap();
    loop {
        let decision = advance_until_decision(state);
        match &decision {
            Decision::CastSpellOrPass { .. } => break,
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&land), "{candidates:?}");
                act(state, Action::ChooseCostTarget(land)).unwrap();
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(state.objects.get(petal).zone, Zone::Stack);
    assert_eq!(state.objects.get(land).zone, Zone::Graveyard);
    assert_eq!(rows_at(state, "/eternal_v1/c6b/six_casts"), 1);
    petal
}

#[test]
fn issue1732_the_cast_with_six_hides_the_land_not_discarded() {
    for me in BOTH {
        super::copied_permanent::check_hidden_land_swap(
            me,
            &["Six", "Lotus Petal", "Mox Ruby", "Forest"],
            &[BOLT],
            |state| {
                retrace_petal(state, me);
                float(state, me.opponent(), &RED);
            },
        );
    }
}

/// `me` casts Lotus Petal from the graveyard with the retrace that Six gives
/// it, and discards a land for that. The game keeps a row about the cast.
#[test]
fn issue1732_a_card_cast_with_the_retrace_of_six_exports() {
    let path = "/eternal_v1/c6b/six_casts";
    let mine = ["Six", "Lotus Petal", "Mox Ruby", "Forest"];
    for me in BOTH {
        let (mut state, lists) = deal(me, &mine, &[BOLT]);
        let petal = retrace_petal(&mut state, me);
        let label = format!("{me:?}, the Petal waits");
        // The opponent keeps a response, so that no pass is forced.
        let mut waiting = state.clone();
        float(&mut waiting, me.opponent(), &RED);
        check_later_versions(&waiting, &lists, &label, UNNAMED, Next::Settle);
        resolve(&mut state, &[]);
        assert_eq!(state.objects.get(petal).zone, Zone::Battlefield);
        let label = format!("{me:?}, the Petal is there");
        check_later_versions(&state, &lists, &label, UNNAMED, Next::Turns(2));
        put(&mut state, petal, Zone::Hand);
        settle(&mut state, &[]);
        let mox = in_hand(&state, me, "Mox Ruby");
        cast(&mut state, me, mox, &[], &[]);
        assert_eq!(rows_at(&state, path), 1, "{label}");
        let label = format!("{me:?}, the Petal is back in the hand");
        check_later_versions(&state, &lists, &label, UNNAMED, Next::Turns(2));
    }
}

/// Reflection of Kiki-Jiki makes a hasty copy of Llanowar Elves and has to
/// sacrifice it at the end step. A row about the token stays for the rest of
/// the game. In every export the token goes at the same time.
#[test]
fn issue1732_the_token_of_reflection_of_kiki_jiki_exports() {
    let fable = "Fable of the Mirror-Breaker";
    let paths = [
        "/standard_v1/hasty_copies",
        "/standard_v1/end_step_sacrifices",
    ];
    for me in BOTH {
        let (mut state, lists) = deal(me, &[fable, ELVES], &[BOLT]);
        let elves = enter(&mut state, me, ELVES);
        let fable = enter(&mut state, me, fable);
        propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
        pass_turns(&mut state, 2, &[]);
        activate(&mut state, me, fable, &ONE, &[elves]);
        let all_elves = |state: &GameState| {
            let cards = state.players[me.index()].battlefield.iter();
            cards.filter(|&&id| shown(state, id) == ELVES).count()
        };
        assert_eq!(all_elves(&state), 2);
        let label = format!("{me:?}, the token is there");
        assert_eq!(paths.map(|path| rows_at(&state, path)), [1, 1], "{label}");
        check_later_versions(&state, &lists, &label, UNNAMED, Next::Turns(1));
        pass_turns(&mut state, 1, &[]);
        assert_eq!(all_elves(&state), 1);
        let label = format!("{me:?}, the token is gone");
        assert_eq!(rows_at(&state, paths[0]), 1, "{label}");
        check_later_versions(&state, &lists, &label, UNNAMED, Next::Turns(2));
    }
}

/// The chapters of the grants of Urza's Saga in `state`, with their timestamps.
fn saga_grants(state: &GameState) -> Vec<(u8, u64)> {
    let saved = state.eternal_v1.as_ref().unwrap();
    let grants = saved.vintage.saga_grant_timestamps.0.iter();
    grants.map(|&(_, chapter, at)| (chapter, at)).collect()
}

/// The game keeps when each chapter of Urza's Saga gave it an ability. Both
/// players' exports keep the chapters and their order, and they work also once
/// the Saga is back in the hand. There the opponent can't tell which of two
/// equal Sagas the rows mean.
#[test]
fn issue1732_the_chapters_of_urzas_saga_export() {
    let detail = "timestamp field `saga_grant_timestamps` has an unexpected shape";
    for me in BOTH {
        let (mut state, lists) = deal(me, &[SAGA, SAGA], &[BOLT]);
        let equal = all_in_hand(&state, me, SAGA);
        assert_eq!(equal.len(), 2);
        act(&mut state, Action::PlayLand(equal[0])).unwrap();
        settle(&mut state, &[]);
        for chapters in 1..=2 {
            let label = format!("{me:?}, chapter {chapters}");
            let grants = saga_grants(&state);
            assert!(grants.iter().map(|row| row.0).eq(1..=chapters), "{label}");
            for &(mode, export) in &EXPORT_MODES[1..] {
                for viewer in BOTH {
                    let at = format!("{label}, {mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let kept = saga_grants(&out.state);
                    assert!(kept.iter().map(|row| row.0).eq(1..=chapters), "{at}");
                    assert!(kept.is_sorted_by(|a, b| a.1 < b.1), "{at}: {kept:?}");
                    let next = out.state.engine.next_effect_timestamp;
                    assert!(kept.iter().all(|row| row.1 < next), "{at}: {kept:?}");
                }
            }
            check_later_versions(&state, &lists, &label, detail, Next::Priority);
            check_later_versions(&state, &lists, &label, detail, Next::Turns(1));
            if chapters == 1 {
                pass_turns(&mut state, 2, &[]);
            }
        }
        put(&mut state, equal[0], Zone::Hand);
        settle(&mut state, &[]);
        assert_eq!(saga_grants(&state).len(), 2);
        let label = format!("{me:?}, back in the hand");
        check_later_versions(&state, &lists, &label, detail, Next::Turns(2));
        let games = [0, 1].map(|second| {
            let mut state = state.clone();
            act(&mut state, Action::PlayLand(equal[second])).unwrap();
            settle(&mut state, &[]);
            assert_eq!(saga_grants(&state).len(), 3);
            state
        });
        let label = format!("{me:?}, one is played");
        same_for_the_opponent(games.each_ref(), &lists, me, &label);
        for state in &games {
            check_later_versions(state, &lists, &label, detail, Next::Turns(2));
        }
    }
}

/// The game keeps the payment for the last spell that was cast. That spell may
/// be back in the hand: Remand returned it, or Recurring Nightmare went there
/// as a cost. The row is only history then. Every export works for both
/// players, and after Recurring Nightmare every export after version 1.
#[test]
fn issue1734_the_last_spell_may_be_back_in_the_hand() {
    for me in BOTH {
        let opponent = me.opponent();
        for name in [RING, "Recurring Nightmare"] {
            let mine = [name, ELVES, "Baleful Strix"];
            let (mut state, lists) = deal(me, &mine, &["Remand", BOLT]);
            let card = in_hand(&state, me, name);
            let label = format!("{name}, {me:?}");
            if name == RING {
                float(&mut state, me, &ONE);
                act(&mut state, Action::CastSpell(card)).unwrap();
                advance_until_decision(&mut state);
                act(&mut state, Action::Pass).unwrap();
                advance_until_decision(&mut state);
                let remand = in_hand(&state, opponent, "Remand");
                let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
                cast(&mut state, opponent, remand, &mana, &[card]);
            } else {
                let elves = enter(&mut state, me, ELVES);
                let strix = in_hand(&state, me, "Baleful Strix");
                put(&mut state, strix, Zone::Graveyard);
                let mana = [(ManaColor::B, 1), (ManaColor::C, 2)];
                cast(&mut state, me, card, &mana, &[]);
                act(&mut state, Action::ActivateAbility(card, 0)).unwrap();
                resolve(&mut state, &[elves, strix]);
                assert_eq!(state.objects.get(strix).zone, Zone::Battlefield);
            }
            assert_eq!(state.objects.get(card).zone, Zone::Hand, "{label}");
            let casts = &state.eternal_v1.as_ref().unwrap().vintage.cast_mana;
            assert!(casts.iter().any(|row| row.spell.object == card), "{label}");
            // Version 1 doesn't link the record of the Nightmare's ability with
            // its return to the hand (#1728).
            let wanted = |mode: &str, _: PlayerId| name == RING || mode != "v1";
            check_exports(&state, &lists, &label, Next::Priority, wanted);
            check_exports(&state, &lists, &label, Next::Turns(2), wanted);
        }
    }
}

/// `me` holds two equal cards. One was cast and went back to the hand, and the
/// game still has its rows: the payment, and for Engineered Explosives also the
/// colors. Every export works. Then one of the two is on the battlefield. The
/// opponent can't tell which one, so each version gives them the same bytes.
#[test]
fn issue1734_old_rows_do_not_tell_which_of_two_equal_cards_they_mean() {
    for me in BOTH {
        for name in [RING, EXPLOSIVES] {
            let mine = [name, name, "Lotus Petal"];
            let (mut state, lists) = deal(me, &mine, &[BOLT]);
            let label = format!("{name}, {me:?}");
            let equal = all_in_hand(&state, me, name);
            assert_eq!(equal.len(), 2, "{label}");
            if name == EXPLOSIVES {
                let colors = [ManaColor::R, ManaColor::G];
                cast_explosives(&mut state, me, equal[0], &colors);
            } else {
                cast(&mut state, me, equal[0], &ONE, &[]);
            }
            put(&mut state, equal[0], Zone::Hand);
            settle(&mut state, &[]);
            assert_eq!(rows_at(&state, "/eternal_v1/vintage/cast_mana"), 1);
            let colors = usize::from(name == EXPLOSIVES);
            assert_eq!(rows_at(&state, "/eternal_v1/s1b/explosives"), colors);
            check_exports(&state, &lists, &label, Next::Priority, |_, _| true);
            check_exports(&state, &lists, &label, Next::Turns(2), |_, _| true);
            let games = [0, 1].map(|second| {
                let mut state = state.clone();
                put(&mut state, equal[second], Zone::Battlefield);
                settle(&mut state, &[]);
                state
            });
            let label = format!("{label}, one is back");
            check_alike(&games.each_ref(), &lists, me.opponent(), &label);
            for state in &games {
                check_exports(state, &lists, &label, Next::Turns(2), |_, _| true);
            }
        }
    }
}

/// Strip Mine destroys Multiversal Passage and Timetwister shuffles it
/// away. The chosen type matters only while that land is in play. The
/// same is true of the names chosen for Flute and Peacekeeper.
#[test]
fn issue1734_a_choice_expires_when_timetwister_shuffles_away_the_permanent() {
    let mut failures = Vec::new();
    for me in BOTH {
        for (name, path) in [
            ("Multiversal Passage", "/eternal_v1/c2a/passage_types"),
            ("Disruptor Flute", "/eternal_v1/s1a/flute_names"),
            ("Anointed Peacekeeper", "/eternal_v1/vintage/chosen_names"),
        ] {
            let (mut state, lists) = deal(me, &[name, "Timetwister"], &["Strip Mine"]);
            let card = in_hand(&state, me, name);
            let strip = in_hand(&state, me.opponent(), "Strip Mine");
            let land = name == "Multiversal Passage";
            if land {
                put(&mut state, strip, Zone::Battlefield);
                act(&mut state, Action::PlayLand(card)).unwrap();
                settle(&mut state, &[]);
            } else {
                let white = [(ManaColor::W, 1), (ManaColor::C, 2)];
                let mana = if name == "Disruptor Flute" {
                    &TWO[..]
                } else {
                    &white[..]
                };
                cast(&mut state, me, card, mana, &[]);
            }
            let label = format!("{name}, {me:?}");
            assert_eq!(state.objects.get(card).zone, Zone::Battlefield, "{label}");
            assert_eq!(rows_at(&state, path), 1, "{label}");
            let live = state.clone();
            if land {
                act(&mut state, Action::Pass).unwrap();
                advance_until_decision(&mut state);
                activate(&mut state, me.opponent(), strip, &[], &[card]);
            } else {
                put(&mut state, card, Zone::Graveyard);
                settle(&mut state, &[]);
            }
            assert_eq!(state.objects.get(card).zone, Zone::Graveyard, "{label}");
            let twister = in_hand(&state, me, "Timetwister");
            let mana = [(ManaColor::U, 1), (ManaColor::C, 2)];
            cast(&mut state, me, twister, &mana, &[]);
            assert!(matches!(
                state.objects.get(card).zone,
                Zone::Library | Zone::Hand
            ));
            assert_eq!(rows_at(&state, path), 1, "{label}");
            for (game, expected) in [(&live, 1), (&state, 0)] {
                for (mode, export) in &EXPORT_MODES[1..] {
                    for viewer in BOTH {
                        let at = format!("{label}, expected {expected} rows, {mode}, {viewer:?}");
                        match export(&token_input(game, viewer, &lists)) {
                            Ok(out) => {
                                let found = rows_at(&out.state, path);
                                if found != expected {
                                    failures.push(format!("{at}: got {found}"));
                                }
                            }
                            Err(error) => failures.push(format!("{at}: {error:?}")),
                        }
                    }
                }
            }
            if failures.is_empty() {
                check_exports(&state, &lists, &label, Next::Priority, |mode, _| {
                    mode != "v1"
                });
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn twist(state: &mut GameState, me: PlayerId) {
    let twister = in_hand(state, me, "Timetwister");
    cast(
        state,
        me,
        twister,
        &[(ManaColor::U, 1), (ManaColor::C, 2)],
        &[],
    );
}

/// Each hand after Timetwister has six Forests and one copy in the same
/// position. Even the caster saw the same draws. Only the shuffle knows
/// whether that copy is the one that had a name.
fn paired_draws(state: &GameState, me: PlayerId, first: ObjectId) -> [GameState; 2] {
    let name = shown(state, first);
    let mut seen = std::collections::BTreeMap::new();
    for seed in 1..=128 {
        let mut game = state.clone();
        game.resample_future_randomness_for_search_v3(seed);
        twist(&mut game, me);
        let cards = all_in_hand(&game, me, name);
        let &[drawn] = cards.as_slice() else { continue };
        let hand = &game.players[me.index()].hand;
        let slot = hand.iter().position(|&id| id == drawn).unwrap();
        if let Some(other) = seen.remove(&(slot, drawn != first)) {
            return if drawn == first {
                [game, other]
            } else {
                [other, game]
            };
        }
        seen.insert((slot, drawn == first), game);
    }
    panic!("no paired draws for {name}, {me:?}");
}

/// Leave the spell on the stack for the opponent's decision.
fn pass_with_spell(state: &mut GameState, me: PlayerId, card: ObjectId) {
    advance_until_decision(state);
    act(state, Action::Pass).unwrap();
    let next = advance_until_decision(state);
    assert!(matches!(next, Decision::CastSpellOrPass { player, .. } if player == me.opponent()));
    assert_eq!(state.stack.last().unwrap().source, card);
}

/// A response puts the Raptor in its library and the owner shuffles while
/// its trigger waits. The trigger still reads the cast from the hand.
#[test]
fn issue1734_a_shuffled_raptor_still_exiles_for_its_hand_cast() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &["Amped Raptor"], &[]);
        let card = in_hand(&state, me, "Amped Raptor");
        float(&mut state, me, &[(ManaColor::R, 1), (ManaColor::C, 1)]);
        act(&mut state, Action::CastSpell(card)).unwrap();
        reply_until(&mut state, &[], |game| {
            game.objects.get(card).zone == Zone::Battlefield && !game.stack.is_empty()
        });
        put(&mut state, card, Zone::Library);
        state.shuffle_library(me).unwrap();
        advance_until_decision(&mut state);
        assert_eq!(state.stack.last().unwrap().source, card);
        assert_eq!(rows_at(&state, "/eternal_v1/e5b/hand_casts"), 1);
        let label = format!("Amped Raptor, {me:?}");
        for (at, mut game, _) in with_loaded_games(&state, &lists, &label, []) {
            assert_eq!(game.stack.len(), 1, "{at}");
            assert!(game.exile.is_empty(), "{at}");
            settle(&mut game, &[]);
            assert_eq!(crate::eternal_cards_v1::energy(&game, me), 2, "{at}");
            assert!(!game.exile.is_empty(), "{at}: no cards exiled");
        }
    }
}

/// After Phlage leaves, a mistaken sacrifice would have no effect.
/// Check the exact cast the waiting trigger reads in each loaded game.
#[test]
fn issue1734_a_shuffled_phlage_keeps_its_escape_cast() {
    let phlage = "Phlage, Titan of Fire's Fury";
    for me in BOTH {
        let mine = [phlage, "Forest", "Island", "Plains", "Swamp", "Mountain"];
        let (mut state, lists) = deal(me, &mine, &[BOLT]);
        propose_and_commit(&mut state, ProposedEvent::draw(me));
        let card = in_hand(&state, me, phlage);
        for cost in state.players[me.index()].hand.clone() {
            put(&mut state, cost, Zone::Graveyard);
        }
        float(&mut state, me, &[(ManaColor::R, 2), (ManaColor::W, 2)]);
        act(&mut state, Action::CastSpell(card)).unwrap();
        for _ in 0..40 {
            let decision = advance_until_decision(&mut state);
            let action = match &decision {
                Decision::CastSpellOrPass { .. } if state.stack.len() == 2 => break,
                Decision::ChooseCostTargets { candidates, .. } => {
                    Action::ChooseCostTarget(candidates[0])
                }
                Decision::ChooseTargets { .. } => {
                    Action::ChooseTarget(Target::Player(me.opponent()))
                }
                _ => reply(&decision, &[]),
            };
            act(&mut state, action).unwrap();
        }
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        assert_eq!(state.stack.len(), 2);
        put(&mut state, card, Zone::Library);
        state.shuffle_library(me).unwrap();
        advance_until_decision(&mut state);
        let label = format!("Phlage, {me:?}");
        for (at, mut game, _) in with_loaded_games(&state, &lists, &label, []) {
            let casts = &game.eternal_v1.as_ref().unwrap().e5b.escaped_casts;
            assert_eq!(casts.len(), 1, "{at}");
            assert_eq!(game.stack.len(), 2, "{at}");
            for trigger in &game.stack {
                let source = trigger.v4.ability_source_contract.unwrap();
                assert_eq!(casts[0].object, source.source, "{at}");
                assert_eq!(
                    casts[0].zone_change_count.checked_add(1),
                    Some(source.zone_change_count),
                    "{at}"
                );
            }
            settle(&mut game, &[]);
            assert_eq!(game.players[me.index()].life, 23, "{at}");
            assert_eq!(game.players[me.opponent().index()].life, 17, "{at}");
        }
    }
}

#[test]
fn issue1750_a_waiting_spell_does_not_identify_the_copy_that_had_a_name() {
    let white = [(ManaColor::W, 1), (ManaColor::C, 2)];
    for me in BOTH {
        for (name, path, mana) in [
            ("Disruptor Flute", "/eternal_v1/s1a/flute_names", &TWO[..]),
            (
                "Anointed Peacekeeper",
                "/eternal_v1/vintage/chosen_names",
                &white[..],
            ),
            (
                "Pithing Needle",
                "/eternal_v1/lurrus/needle_names",
                &ONE[..],
            ),
            (
                "Phyrexian Revoker",
                "/eternal_v1/e7b/revoker_names",
                &TWO[..],
            ),
        ] {
            let (mut state, lists) = deal(me, &[name, name, "Timetwister"], &[]);
            let first = in_hand(&state, me, name);
            cast(&mut state, me, first, mana, &[]);
            put(&mut state, first, Zone::Graveyard);
            settle(&mut state, &[]);
            let label = format!("{name} on the stack, {me:?}");
            let games = paired_draws(&state, me, first).map(|mut game| {
                // The caster has priority after Timetwister, before casting
                // the card they drew. Only the caster tracks their hand.
                let card = in_hand(&game, me, name);
                float(&mut game, me, mana);
                let marks = cast_mark(&mut game, me, card);
                act(&mut game, Action::CastSpell(card)).unwrap();
                pass_with_spell(&mut game, me, card);
                assert_eq!(rows_at(&game, path), 1, "{label}");
                (game, marks)
            });
            for viewer in [me.opponent(), me] {
                for (mode, export) in EXPORT_MODES {
                    let at = format!("{label}, {viewer:?}, {mode}");
                    let [a, b] = games.each_ref().map(|(game, marks)| {
                        let mut input = token_input(game, viewer, &lists);
                        if viewer == me && mode != "v1" {
                            assert_export_refused(
                                export(&input),
                                RefusalCodeV1::R1,
                                crate::infoset_v1::export::R1_SAME_NAME_BATCH_DETAIL,
                                &at,
                            );
                            input.marks = Some(marks);
                        }
                        export(&input).map(|out| {
                            assert_eq!(rows_at(&out.state, path), 0, "{at}");
                            let mut played = super::super::timestamps::imported(&out, viewer, &at);
                            assert_eq!(played.stack.len(), 1, "{at}");
                            settle(&mut played, &[]);
                            assert_eq!(rows_at(&played, path), 1, "{at}");
                            out.bytes
                        })
                    });
                    assert!(
                        a == b,
                        "{at}: different exports, {:?} vs {:?}",
                        a.as_ref().err(),
                        b.as_ref().err()
                    );
                    if mode != "v1" {
                        a.unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    }
                }
            }
        }
    }
}

/// Control for resolving the ability after import. Explosives is still
/// visible in the graveyard, so this does not test retention after a shuffle.
#[test]
fn issue1734_waiting_explosives_still_destroy_the_one_mana_creature() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[EXPLOSIVES], &[ELVES]);
        let elves = enter(&mut state, me.opponent(), ELVES);
        let card = in_hand(&state, me, EXPLOSIVES);
        cast_explosives(&mut state, me, card, &[ManaColor::R]);
        float(&mut state, me, &TWO);
        act(&mut state, Action::ActivateAbility(card, 0)).unwrap();
        advance_until_decision(&mut state);
        assert_eq!(state.objects.get(card).zone, Zone::Graveyard);
        let label = format!("Explosives waiting, {me:?}");
        for (at, mut game, [target]) in with_loaded_games(&state, &lists, &label, [elves]) {
            assert_eq!(game.stack.len(), 1, "{at}");
            assert_eq!(game.objects.get(target).zone, Zone::Battlefield, "{at}");
            settle(&mut game, &[]);
            assert_eq!(game.objects.get(target).zone, Zone::Graveyard, "{at}");
        }
    }
}

#[test]
fn issue1734_explosives_on_the_stack_does_not_need_its_old_charge_count() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &[EXPLOSIVES, "Timetwister"], &[]);
        let card = in_hand(&state, me, EXPLOSIVES);
        cast_explosives(&mut state, me, card, &[ManaColor::R]);
        activate(&mut state, me, card, &TWO, &[]);
        assert_eq!(state.objects.get(card).zone, Zone::Graveyard);
        twist(&mut state, me);
        while state.objects.get(card).zone == Zone::Library {
            propose_and_commit(&mut state, ProposedEvent::draw(me));
        }
        assert_eq!(state.objects.get(card).zone, Zone::Hand);
        float(&mut state, me, &RED);
        act(&mut state, Action::CastSpell(card)).unwrap();
        advance_until_decision(&mut state);
        act(&mut state, Action::ChooseEffectOption(1)).unwrap();
        pass_with_spell(&mut state, me, card);
        assert_eq!(rows_at(&state, "/eternal_v1/s1b/explosives"), 1);
        check_exports(
            &state,
            &lists,
            "Explosives cast again",
            Next::Priority,
            |mode, _| mode != "v1",
        );
    }
}

#[test]
fn issue1734_a_shuffled_chrome_mox_loses_its_imprint() {
    for me in BOTH {
        let (mut state, lists) = deal(me, &["Chrome Mox", BOLT, "Timetwister"], &[]);
        let mox = in_hand(&state, me, "Chrome Mox");
        let bolt = in_hand(&state, me, BOLT);
        cast(&mut state, me, mox, &[], &[bolt]);
        assert_eq!(state.objects.get(bolt).zone, Zone::Exile);
        let path = "/eternal_v1/e3/imprints";
        for viewer in BOTH {
            for (mode, export) in &EXPORT_MODES[1..] {
                let out = export(&token_input(&state, viewer, &lists)).unwrap();
                let id = super::copied_permanent::number(&out, mox).unwrap();
                let payload = PayloadV1::new(&out, &import_template(), viewer, 0).unwrap();
                let loaded = payload.import().unwrap();
                let colors =
                    crate::eternal_cards_v1::e3::imprint_mana_colors(loaded.game_state(), id);
                assert_eq!(colors, [ManaColor::R], "{me:?}, {mode}, {viewer:?}");
            }
        }
        put(&mut state, mox, Zone::Graveyard);
        settle(&mut state, &[]);
        twist(&mut state, me);
        assert_eq!(state.objects.get(bolt).zone, Zone::Exile);
        assert_eq!(rows_at(&state, path), 1);
        check_exports(
            &state,
            &lists,
            "Chrome Mox shuffled away",
            Next::Priority,
            |mode, _| mode != "v1",
        );
    }
}

/// Only Forests remain in the caster's hand and library. Both views can
/// therefore discard the first two cards and compare the result of resolving
/// the spell, including its move to exile.
fn check_looting_resolution(state: &GameState, lists: &[Vec<u16>; 2], me: PlayerId, label: &str) {
    let finish = |mut game: GameState, at: &str| {
        let hand = &game.players[me.index()].hand;
        let picks = [hand[0], hand[1]];
        let library = game.players[me.index()].library.len();
        resolve(&mut game, &picks);
        assert_eq!(game.players[me.index()].library.len() + 2, library, "{at}");
        assert_eq!(discard_rows(&game).len(), 2, "{at}");
        assert!(
            game.exile.iter().any(|&id| shown(&game, id) == LOOTING),
            "{at}"
        );
        public_outcome(&game)
    };
    let expected = finish(state.clone(), label);
    let template = import_template();
    for (mode, export) in &EXPORT_MODES[1..] {
        for viewer in BOTH {
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = export(&token_input(state, viewer, lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
            let loaded = payload
                .import()
                .unwrap_or_else(|error| panic!("{at}: {error}"));
            assert_eq!(finish(loaded.game_state().clone(), &at), expected, "{at}");
        }
    }
}

fn flashback_question(state: &mut GameState, me: PlayerId, name: &str) -> (ObjectId, ObjectId) {
    let ring = enter(state, me.opponent(), RING);
    let spell = in_hand(state, me, name);
    put(state, spell, Zone::Graveyard);
    let mage = in_hand(state, me, "Snapcaster Mage");
    put(state, mage, Zone::Battlefield);
    settle(state, &[spell]);
    // Enough for either cost.
    let mana = [(ManaColor::R, 1), (ManaColor::G, 1), (ManaColor::C, 2)];
    float(state, me, &mana);
    // The opponent keeps a response, so that no pass is forced.
    float(state, me.opponent(), &RED);
    act(state, Action::CastSpell(spell)).unwrap();
    let menu = advance_until_decision(state);
    assert!(
        matches!(
            menu,
            Decision::ChooseEffectOption {
                option_count: 2,
                ..
            }
        ),
        "{menu:?}"
    );
    (spell, ring)
}

#[test]
fn issue1734_neither_flashback_cost_reveals_a_hidden_land() {
    for me in BOTH {
        for cost in [0, 1] {
            super::copied_permanent::check_hidden_land_swap(
                me,
                &[LOOTING, "Snapcaster Mage"],
                &[RING, BOLT],
                |state| {
                    let (spell, _) = flashback_question(state, me, LOOTING);
                    act(state, Action::ChooseEffectOption(cost)).unwrap();
                    reply_until(state, &[], |_| true);
                    assert_eq!(state.objects.get(spell).zone, Zone::Stack);
                },
            );
        }
    }
}

/// Faithless Looting and Ancient Grudge have a flashback cost of their own, and
/// Snapcaster Mage gives them a second one. The game checks the choice between
/// the two while `me` chooses and while the spell waits. Every export after
/// version 1 keeps the card in that row, for both players, and plays on.
#[test]
fn issue1734_a_spell_with_two_flashback_costs_exports() {
    let detail = "the export's stack continuation does not authenticate: ";
    for me in BOTH {
        for name in [LOOTING, "Ancient Grudge"] {
            let (mut state, lists) = deal(me, &[name, "Snapcaster Mage"], &[RING, BOLT]);
            let (spell, ring) = flashback_question(&mut state, me, name);
            for &(mode, export) in &EXPORT_MODES[1..] {
                for viewer in BOTH {
                    let at = format!("{name}, {me:?} chooses, {mode}, {viewer:?}");
                    let out = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    import_and_resume(&import_template(), &state, &out, viewer, &at);
                }
            }
            for cost in [0, 1] {
                let mut state = state.clone();
                act(&mut state, Action::ChooseEffectOption(cost)).unwrap();
                loop {
                    let decision = advance_until_decision(&mut state);
                    if matches!(decision, Decision::CastSpellOrPass { .. }) {
                        break;
                    }
                    act(&mut state, reply(&decision, &[ring])).unwrap();
                }
                assert_eq!(state.objects.get(spell).zone, Zone::Stack);
                let label = format!("{name}, {me:?}, cost {cost}");
                check_later_versions(&state, &lists, &label, detail, Next::Priority);
                if name == LOOTING {
                    check_looting_resolution(&state, &lists, me, &label);
                } else {
                    check_later_versions(&state, &lists, &label, detail, Next::Settle);
                }
            }
        }
    }
}

/// `me` casts Portent on `target`. They put the three cards back in some order
/// and shuffle or not. Returns the game after that, and after they drew the
/// card for it at the next upkeep.
fn cast_portent(
    mut state: GameState,
    me: PlayerId,
    target: PlayerId,
    shuffle: bool,
) -> [GameState; 2] {
    float(&mut state, me, &[(ManaColor::U, 1)]);
    let portent = in_hand(&state, me, "Portent");
    act(&mut state, Action::CastSpell(portent)).unwrap();
    loop {
        let decision = advance_until_decision(&mut state);
        let action = match &decision {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(target)),
            Decision::ChooseEffectTargets { legal_targets, .. } if !legal_targets.is_empty() => {
                Action::ChooseEffectTarget(legal_targets[0])
            }
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(u16::from(!shuffle)),
            other => reply(other, &[]),
        };
        act(&mut state, action).unwrap();
    }
    assert_eq!(state.objects.get(portent).zone, Zone::Graveyard);
    let looked = state.clone();
    let cards = state.players[me.index()].library.len();
    reply_until(&mut state, &[], |state| !state.stack.is_empty());
    settle(&mut state, &[]);
    assert_eq!(state.players[me.index()].library.len(), cards - 1);
    [looked, state]
}

/// The history names the three cards that the caster of Portent looked at. The
/// other player's exports hold a stand-in for each, so two games with other
/// cards on top give them the same bytes. Every export after version 1 works
/// for both players.
#[test]
fn issue1737_portent_does_not_show_the_cards_that_its_caster_saw() {
    let mine = ["Portent", BOLT, "Forest", "Forest", "Forest", RING, ELVES];
    let theirs = [BOLT, "Island", "Island", "Island", "Island", RING, ELVES];
    for me in BOTH {
        for target in BOTH {
            for shuffle in [false, true] {
                let lists = deal(me, &mine, &theirs).1;
                let games = [0, 3].map(|other| {
                    let (mut state, _) = deal(me, &mine, &theirs);
                    let library = &mut state.players[target.index()].library;
                    library.swap(0, other);
                    let top = shown(&state, state.players[target.index()].library[0]);
                    assert_eq!(top == RING, other == 0);
                    cast_portent(state, me, target, shuffle)
                });
                for (at, when) in ["looked", "drawn"].into_iter().enumerate() {
                    let label = format!("{me:?} on {target:?}, shuffled: {shuffle}, {when}");
                    let games = games.each_ref().map(|game| &game[at]);
                    same_for_the_opponent(games, &lists, me, &label);
                    for state in games {
                        check_exports(state, &lists, &label, Next::Turns(1), |mode, _| {
                            mode != "v1"
                        });
                    }
                }
            }
        }
    }
}

/// `me` draws a Lightning Bolt that they saw with Portent, and holds an equal
/// one that was in the hand before. Then they cast one of the two. The opponent
/// can't tell which one, although the history names only one of them.
#[test]
fn issue1737_portent_does_not_tell_which_of_two_equal_cards_was_cast() {
    let mine = [
        "Portent", BOLT, "Forest", "Forest", "Forest", BOLT, BOLT, BOLT,
    ];
    for me in BOTH {
        let (state, lists) = deal(me, &mine, &[BOLT]);
        let old = in_hand(&state, me, BOLT);
        let [looked, mut state] = cast_portent(state, me, me, false);
        let hand = looked.players[me.index()].hand.clone();
        let drawn = all_in_hand(&state, me, BOLT);
        let drawn = drawn.into_iter().find(|id| !hand.contains(id)).unwrap();
        pass_turns(&mut state, 1, &[]);
        reply_until(&mut state, &[], |state| {
            state.active_player == me && state.step == crate::state::Step::Main1
        });
        let games = [old, drawn].map(|bolt| {
            let mut state = state.clone();
            float(&mut state, me, &RED);
            act(&mut state, Action::CastSpell(bolt)).unwrap();
            advance_until_decision(&mut state);
            act(
                &mut state,
                Action::ChooseTarget(Target::Player(me.opponent())),
            )
            .unwrap();
            resolve(&mut state, &[]);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            state
        });
        let label = format!("{me:?}");
        same_for_the_opponent(games.each_ref(), &lists, me, &label);
        for state in &games {
            check_exports(state, &lists, &label, Next::Turns(1), |mode, _| {
                mode != "v1"
            });
        }
    }
}

/// `me` holds two equal cards. One entered, `me` chose a name or a creature
/// type for it, and it went back to the hand, where the game still has its row.
/// Every export works. When one of the two enters again the opponent gets
/// the same bytes or the same refusal for both cards. Once the next spell
/// takes the payment slot, every export works again.
#[test]
fn issue1750_a_chosen_name_does_not_tell_which_of_two_equal_cards_entered() {
    let [needle, chain] = ["Pithing Needle", "Chain of Vapor"];
    for me in BOTH {
        for (name, path) in [
            (needle, "/eternal_v1/lurrus/needle_names"),
            ("Phyrexian Revoker", "/eternal_v1/e7b/revoker_names"),
            ("Cavern of Souls", "/eternal_v1/e3/cavern_types"),
        ] {
            let (mut state, lists) = deal(me, &[name, name, chain, ELVES, "Lotus Petal"], &[BOLT]);
            let label = format!("{name}, {me:?}");
            let equal = all_in_hand(&state, me, name);
            assert_eq!(equal.len(), 2, "{label}");
            let enter = |state: &mut GameState, card: ObjectId| {
                if name == needle {
                    cast(state, me, card, &ONE, &[]);
                } else {
                    put(state, card, Zone::Battlefield);
                    settle(state, &[]);
                }
                assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
            };
            enter(&mut state, equal[0]);
            assert_eq!(rows_at(&state, path), 1, "{label}");
            check_exports(&state, &lists, &label, Next::Turns(2), |_, _| true);
            if name == needle {
                let chain = in_hand(&state, me, chain);
                cast(&mut state, me, chain, &[(ManaColor::U, 1)], &[equal[0]]);
                assert_eq!(state.objects.get(equal[0]).zone, Zone::Hand);
            } else {
                put(&mut state, equal[0], Zone::Hand);
                settle(&mut state, &[]);
            }
            assert_eq!(rows_at(&state, path), 1, "{label}");
            let at = format!("{label}, back in the hand");
            check_exports(&state, &lists, &at, Next::Turns(2), |_, _| true);
            let mut games = [0, 1].map(|second| {
                let mut state = state.clone();
                enter(&mut state, equal[second]);
                assert_eq!(rows_at(&state, path), second + 1, "{label}");
                state
            });
            let label = format!("{label}, one entered again");
            if name == needle {
                check_recast(games.each_ref(), &lists, me, &label, Some(&state));
                for state in &mut games {
                    cast_free(state, me, "Lotus Petal");
                }
            }
            check_alike(&games.each_ref(), &lists, me.opponent(), &label);
            for state in &games {
                check_exports(state, &lists, &label, Next::Turns(2), |_, _| true);
            }
        }
    }
}

/// Remove the mana between announcement and payment so the engine
/// takes back the cast and publishes a stack return without a move.
fn withdraw(game: &mut GameState, me: PlayerId, first: ObjectId, mana: &[(ManaColor, u8)]) {
    float(game, me, mana);
    let before = game.objects.get(first).zone_change_count;
    act(game, Action::CastSpell(first)).unwrap();
    assert_eq!(game.objects.get(first).zone, Zone::Stack);
    assert!(game.engine.pending_cast.is_some());
    game.players[me.index()].mana_pool.fill(0);
    settle(game, &[]);
    assert_eq!(game.objects.get(first).zone, Zone::Hand);
    assert_eq!(game.objects.get(first).zone_change_count, before + 2);
}

fn cast_at_opponent(game: &mut GameState, spell: ObjectId, mana: &[(ManaColor, u8)], pay: bool) {
    let me = game.objects.get(spell).owner;
    float(game, me, mana);
    act(game, Action::CastSpell(spell)).unwrap();
    let choice = advance_until_decision(game);
    assert!(matches!(choice, Decision::ChooseTargets { .. }));
    if !pay {
        game.players[me.index()].mana_pool.fill(0);
    }
    act(game, Action::ChooseTarget(Target::Player(me.opponent()))).unwrap();
    settle(game, &[]);
    let zone = if pay { Zone::Graveyard } else { Zone::Hand };
    assert_eq!(game.objects.get(spell).zone, zone);
}

#[test]
fn issue1750_two_withdrawn_spells_do_not_identify_the_bolt_cast_later() {
    let incinerate = "Incinerate";
    let two = [(ManaColor::R, 1), (ManaColor::C, 1)];
    for me in BOTH {
        let viewer = me.opponent();
        let (mut state, lists) = deal(me, &[BOLT, BOLT, incinerate], &[]);
        let bolts = all_in_hand(&state, me, BOLT);
        let burn = in_hand(&state, me, incinerate);
        cast_at_opponent(&mut state, bolts[0], &RED, false);
        cast_at_opponent(&mut state, burn, &two, false);
        cast_at_opponent(&mut state, burn, &two, true);
        let games = [bolts[0], bolts[1]].map(|bolt| {
            let mut game = state.clone();
            cast_at_opponent(&mut game, bolt, &RED, true);
            assert_eq!(game.players[viewer.index()].life, 14);
            game
        });
        assert_eq!(
            games[0].reveal_meaning_v3.transcript(viewer),
            games[1].reveal_meaning_v3.transcript(viewer)
        );
        for (mode, export) in EXPORT_MODES {
            for (index, game) in games.iter().enumerate() {
                let at = format!("{me:?}, {mode}");
                let refuse = |state| {
                    let result = export(&token_input(state, viewer, &lists));
                    let detail = crate::infoset_v1::export::R2_ORDER_DETAIL_V1;
                    assert_export_refused(result, RefusalCodeV1::R2, detail, &at);
                };
                refuse(game);
                // Without a transcript the old ambiguity remains. Only
                // the withdrawn Bolt ties with Incinerate in tracked_order.
                if mode != "reveal_v4" {
                    let mut legacy = game.clone();
                    legacy.reveal_meaning_v3 = Default::default();
                    if index == 0 {
                        refuse(&legacy);
                    } else {
                        // The last payment names the revealed Bolt on the stack.
                        assert_export_refused(
                            export(&token_input(&legacy, viewer, &lists)),
                            RefusalCodeV1::R1,
                            crate::infoset_v1::export::R1_SAME_NAME_HAND_REVEAL_DETAIL,
                            &at,
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn issue1750_a_later_withdrawal_does_not_hide_an_earlier_bolt() {
    for me in BOTH {
        let viewer = me.opponent();
        let (mut game, lists) = deal(me, &[BOLT, BOLT, "Lotus Petal"], &[]);
        let bolts = all_in_hand(&game, me, BOLT);
        cast_at_opponent(&mut game, bolts[0], &RED, true);
        cast_free(&mut game, me, "Lotus Petal");
        cast_at_opponent(&mut game, bolts[1], &RED, false);
        assert_eq!(game.players[viewer.index()].life, 17);
        assert_eq!(game.objects.get(bolts[0]).zone, Zone::Graveyard);
        assert_eq!(game.objects.get(bolts[1]).zone, Zone::Hand);
        for (mode, export) in EXPORT_MODES {
            let out = export(&token_input(&game, viewer, &lists))
                .unwrap_or_else(|error| panic!("{me:?}, {mode}: {error:?}"));
            if mode == "reveal_v4" {
                let hand = out.state.known_hand_cards(viewer, me);
                assert_eq!(hand.len(), 1);
                assert_eq!(shown(&out.state, hand[0].object), BOLT);
            }
        }
    }
}

fn check_withdrawn_histories(
    games: &[GameState; 2],
    lists: &[Vec<u16>; 2],
    viewer: PlayerId,
    detail: &str,
) {
    let journal = |game: &GameState| game.reveal_meaning_v3.transcript(viewer).unwrap();
    assert_eq!(journal(&games[0]), journal(&games[1]));
    for (mode, export) in EXPORT_MODES {
        for state in games {
            let at = format!("{viewer:?}, {mode}");
            let out = export(&token_input(state, viewer, lists));
            assert_export_refused(out, RefusalCodeV1::R2, detail, &at);
        }
    }
}

/// Sanctuary makes the top card public. The withdrawn copy has two extra
/// zone changes, but the viewer cannot tell which Push went on top.
#[test]
fn issue1750_mystic_sanctuary_does_not_identify_the_withdrawn_fatal_push() {
    let push = "Fatal Push";
    let land = "Mystic Sanctuary";
    let black = [(ManaColor::B, 1)];
    for me in BOTH {
        let viewer = me.opponent();
        let mine = [push, push, land, "Island", "Island", "Island", push, push];
        let (mut game, lists) = deal(me, &mine, &[ELVES, ELVES]);
        propose_and_commit(&mut game, ProposedEvent::draw(me));
        for _ in 0..3 {
            enter(&mut game, me, "Island");
        }
        let target = enter(&mut game, viewer, ELVES);
        enter(&mut game, viewer, ELVES);
        let pushes = all_in_hand(&game, me, push);
        let sanctuary = in_hand(&game, me, land);
        float(&mut game, me, &black);
        act(&mut game, Action::CastSpell(pushes[0])).unwrap();
        let choice = advance_until_decision(&mut game);
        assert!(matches!(choice, Decision::ChooseTargets { .. }));
        game.players[me.index()].mana_pool.fill(0);
        act(&mut game, Action::ChooseTarget(Target::Object(target))).unwrap();
        settle(&mut game, &[]);
        assert_eq!(game.objects.get(pushes[0]).zone, Zone::Hand);
        let games = [pushes[0], pushes[1]].map(|spell| {
            let mut state = game.clone();
            cast(&mut state, me, spell, &black, &[target]);
            assert_eq!(state.objects.get(target).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
            act(&mut state, Action::PlayLand(sanctuary)).unwrap();
            assert!(!state.objects.get(sanctuary).tapped);
            settle(&mut state, &[spell]);
            assert_eq!(state.players[me.index()].library.first(), Some(&spell));
            let seen = state.known_library_cards(viewer, me);
            let top = seen.iter().find(|row| row.position == 0).unwrap();
            assert_eq!(top.object, spell);
            state
        });
        check_withdrawn_histories(&games, &lists, viewer, WITHDRAWN_DETAIL);
        // Without a transcript the base's generation check still applies.
        let mut legacy = games[0].clone();
        legacy.reveal_meaning_v3 = Default::default();
        for &(mode, export) in &EXPORT_MODES[..3] {
            let out = export(&token_input(&legacy, viewer, &lists));
            assert!(
                matches!(
                    out,
                    Err(ExportErrorV1::Refused {
                        code: RefusalCodeV1::R5,
                        ..
                    })
                ),
                "{me:?}, {mode}"
            );
        }
    }
}

#[test]
fn issue1750_withdrawing_only_bolts_does_not_identify_the_copies_cast_later() {
    for me in BOTH {
        let viewer = me.opponent();
        let (mut start, lists) = deal(me, &[BOLT, BOLT, "Lotus Petal"], &[]);
        let bolts = all_in_hand(&start, me, BOLT);
        cast_at_opponent(&mut start, bolts[0], &RED, false);
        // After one or two attempts with the first Bolt, pay for either.
        // Lotus Petal replaces the last payment. Only the history remains.
        for twice in [false, true] {
            let games = [0, 1].map(|which| {
                let mut game = start.clone();
                if twice {
                    cast_at_opponent(&mut game, bolts[0], &RED, false);
                }
                cast_at_opponent(&mut game, bolts[which], &RED, true);
                cast_free(&mut game, me, "Lotus Petal");
                assert_eq!(game.players[viewer.index()].life, 17);
                game
            });
            check_withdrawn_histories(&games, &lists, viewer, WITHDRAWN_DETAIL);
        }
        // Take back the same Bolt twice or each Bolt once, then pay for both.
        let games = [0, 1].map(|which| {
            let mut game = start.clone();
            cast_at_opponent(&mut game, bolts[which], &RED, false);
            for &bolt in &bolts {
                cast_at_opponent(&mut game, bolt, &RED, true);
            }
            assert_eq!(game.players[viewer.index()].life, 14);
            game
        });
        let order = crate::infoset_v1::export::R2_ORDER_DETAIL_V1;
        check_withdrawn_histories(&games, &lists, viewer, order);
    }
}

/// The other failed cast ties with just one of the two Bolts. The public
/// reason for refusing must be the same whichever Bolt the player pays for.
fn check_bolt_after_failure(mut game: GameState, lists: &[Vec<u16>; 2], me: PlayerId) {
    let viewer = me.opponent();
    let bolts = all_in_hand(&game, me, BOLT);
    cast_at_opponent(&mut game, bolts[0], &RED, false);
    let games = [0, 1].map(|which| {
        let mut state = game.clone();
        cast_at_opponent(&mut state, bolts[which], &RED, true);
        cast_free(&mut state, me, "Lotus Petal");
        assert_eq!(state.players[viewer.index()].life, 17);
        state
    });
    check_withdrawn_histories(&games, lists, viewer, WITHDRAWN_DETAIL);
}

#[test]
fn issue1750_the_viewers_withdrawn_spell_does_not_identify_the_bolt() {
    for me in BOTH {
        let viewer = me.opponent();
        let (mut game, lists) = deal(me, &[BOLT, BOLT, "Lotus Petal"], &[BOLT]);
        let reply = in_hand(&game, viewer, BOLT);
        float(&mut game, viewer, &RED);
        act(&mut game, Action::Pass).unwrap();
        advance_until_decision(&mut game);
        assert_eq!(game.priority_player, viewer);
        cast_at_opponent(&mut game, reply, &RED, false);
        assert_eq!(game.priority_player, me);
        check_bolt_after_failure(game, &lists, me);
    }
}

#[test]
fn issue1750_an_unpaid_madness_cast_does_not_identify_the_bolt() {
    for me in BOTH {
        let mine = [LOOTING, "Fiery Temper", BOLT, BOLT, "Lotus Petal"];
        let (mut game, lists) = deal(me, &mine, &[]);
        let looting = in_hand(&game, me, LOOTING);
        let temper = in_hand(&game, me, "Fiery Temper");
        float(&mut game, me, &RED);
        act(&mut game, Action::CastSpell(looting)).unwrap();
        for _ in 0..40 {
            let action = match advance_until_decision(&mut game) {
                Decision::Discard { count: 2, .. } => {
                    let forest = in_hand(&game, me, "Forest");
                    Action::Discard(vec![temper, forest])
                }
                Decision::ChooseMadnessCast { card, .. } => {
                    assert_eq!(card, temper);
                    Action::ChooseMadnessCast(true)
                }
                Decision::ChooseTargets { spell, .. } => {
                    assert_eq!(spell, temper);
                    break;
                }
                other => reply(&other, &[]),
            };
            act(&mut game, action).unwrap();
        }
        let target = Target::Player(me.opponent());
        act(&mut game, Action::ChooseTarget(target)).unwrap();
        settle(&mut game, &[]);
        assert_eq!(game.objects.get(temper).zone, Zone::Graveyard);
        assert_eq!(game.players[me.opponent().index()].life, 20);
        // Clear the discard rows so v1 also reaches the ordering check.
        pass_turns(&mut game, 2, &[]);
        assert!(discard_rows(&game).is_empty());
        check_bolt_after_failure(game, &lists, me);
    }
}

fn check_public_reveals(game: &GameState, lists: &[Vec<u16>; 2]) {
    let mut legacy = game.clone();
    legacy.reveal_meaning_v3 = Default::default();
    for viewer in BOTH {
        for (mode, export) in EXPORT_MODES {
            let read = |state| {
                export(&token_input(state, viewer, lists))
                    .unwrap_or_else(|error| panic!("{viewer:?}, {mode}: {error:?}"))
                    .bytes
            };
            let bytes = read(game);
            if mode != "reveal_v4" {
                assert!(read(&legacy) == bytes, "{viewer:?}, {mode}");
            }
        }
    }
}

#[test]
fn issue1750_remand_is_a_committed_return_even_with_two_copies() {
    for me in BOTH {
        let viewer = me.opponent();
        let (mut game, lists) = deal(me, &[RING, RING, "Lotus Petal"], &["Remand"]);
        let ring = in_hand(&game, me, RING);
        let remand = in_hand(&game, viewer, "Remand");
        float(&mut game, me, &ONE);
        act(&mut game, Action::CastSpell(ring)).unwrap();
        advance_until_decision(&mut game);
        act(&mut game, Action::Pass).unwrap();
        advance_until_decision(&mut game);
        let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
        cast(&mut game, viewer, remand, &mana, &[ring]);
        assert_eq!(game.objects.get(ring).zone, Zone::Hand);
        cast(&mut game, me, ring, &ONE, &[]);
        cast_free(&mut game, me, "Lotus Petal");
        check_public_reveals(&game, &lists);
    }
}

#[test]
fn issue1750_playing_two_cards_seen_by_duress_still_exports_without_a_transcript() {
    for me in BOTH {
        let viewer = me.opponent();
        // The rest of the hand is Islands. Duress can discard nothing.
        let (mut game, lists) = deal(viewer, &["Duress", "Lotus Petal"], &[ELVES]);
        let duress = in_hand(&game, viewer, "Duress");
        let land = in_hand(&game, me, "Island");
        let elves = in_hand(&game, me, ELVES);
        float(&mut game, viewer, &[(ManaColor::B, 1)]);
        act(&mut game, Action::CastSpell(duress)).unwrap();
        let choice = advance_until_decision(&mut game);
        assert!(matches!(choice, Decision::ChooseTargets { .. }));
        act(&mut game, Action::ChooseTarget(Target::Player(me))).unwrap();
        resolve(&mut game, &[]);
        let seen = game.known_hand_cards(viewer, me);
        for card in [land, elves] {
            assert!(seen.iter().any(|row| row.object == card));
        }
        pass_turns(&mut game, 1, &[]);
        act(&mut game, Action::PlayLand(land)).unwrap();
        settle(&mut game, &[]);
        cast(&mut game, me, elves, &[(ManaColor::G, 1)], &[]);
        // Replace the last payment so it no longer names a revealed spell.
        pass_turns(&mut game, 1, &[]);
        cast_free(&mut game, viewer, "Lotus Petal");
        check_public_reveals(&game, &lists);
    }
}

#[test]
fn issue1750_recasting_two_returned_creatures_still_exports_without_a_transcript() {
    for me in BOTH {
        let birds = "Birds of Paradise";
        let (mut game, lists) = deal(me, &[ELVES, ELVES, birds, "Lotus Petal"], &[]);
        let creatures = [in_hand(&game, me, ELVES), in_hand(&game, me, birds)];
        for zone in [Zone::Battlefield, Zone::Hand] {
            for card in creatures {
                put(&mut game, card, zone);
            }
            settle(&mut game, &[]);
        }
        for card in creatures {
            cast(&mut game, me, card, &[(ManaColor::G, 1)], &[]);
            assert_eq!(game.objects.get(card).zone, Zone::Battlefield);
        }
        cast_free(&mut game, me, "Lotus Petal");
        check_public_reveals(&game, &lists);
    }
}

#[test]
fn issue1750_duress_does_not_identify_the_needle_cast_again() {
    let needle = "Pithing Needle";
    let chain = "Chain of Vapor";
    for me in BOTH {
        let viewer = me.opponent();
        let hand = [needle, needle, chain, "Lotus Petal", BOLT];
        let (mut game, lists) = deal(viewer, &["Duress", "Lotus Petal"], &hand);
        let duress = in_hand(&game, viewer, "Duress");
        let bolt = in_hand(&game, me, BOLT);
        float(&mut game, viewer, &[(ManaColor::B, 1)]);
        act(&mut game, Action::CastSpell(duress)).unwrap();
        let target = advance_until_decision(&mut game);
        assert!(
            matches!(target, Decision::ChooseTargets { .. }),
            "{target:?}"
        );
        act(&mut game, Action::ChooseTarget(Target::Player(me))).unwrap();
        resolve(&mut game, &[bolt]);
        assert_eq!(game.objects.get(bolt).zone, Zone::Graveyard);
        pass_turns(&mut game, 1, &[]);
        assert!(discard_rows(&game).is_empty());

        let cards = all_in_hand(&game, me, needle);
        assert_eq!(cards.len(), 2);
        for withdrawn in [false, true] {
            let mut game = game.clone();
            if withdrawn {
                withdraw(&mut game, me, cards[0], &ONE);
            }
            cast(&mut game, me, cards[0], &ONE, &[]);
            let bounce = in_hand(&game, me, chain);
            cast(&mut game, me, bounce, &[(ManaColor::U, 1)], &[cards[0]]);
            assert_eq!(game.objects.get(cards[0]).zone, Zone::Hand);
            let mut games = [0, 1].map(|index| {
                let mut game = game.clone();
                cast(&mut game, me, cards[index], &ONE, &[]);
                assert_eq!(rows_at(&game, "/eternal_v1/lurrus/needle_names"), index + 1);
                cast_free(&mut game, me, "Lotus Petal");
                game
            });
            let label = format!("Duress, {me:?}, withdrawn {withdrawn}");
            for (index, game) in games.iter_mut().enumerate() {
                // Duress showed the Petal too. Its payment still names
                // the spell on the stack after it entered play.
                if !withdrawn {
                    for (mode, export) in EXPORT_MODES {
                        assert_export_refused(
                            export(&token_input(game, viewer, &lists)),
                            RefusalCodeV1::R1,
                            crate::infoset_v1::export::R1_SAME_NAME_HAND_REVEAL_DETAIL,
                            &format!("{label}, Needle {index}, {mode}"),
                        );
                    }
                }
                // The viewer's own Petal replaces that payment, so only
                // the Needle histories can account for a refusal below.
                pass_turns(game, 1, &[]);
                cast_free(game, viewer, "Lotus Petal");
            }
            if withdrawn {
                for game in &games {
                    let mut legacy = game.clone();
                    legacy.reveal_meaning_v3 = Default::default();
                    for (mode, export) in EXPORT_MODES {
                        assert_export_refused(
                            export(&token_input(game, viewer, &lists)),
                            RefusalCodeV1::R2,
                            WITHDRAWN_DETAIL,
                            &label,
                        );
                        if mode != "reveal_v4" {
                            assert_export_refused(
                                export(&token_input(&legacy, viewer, &lists)),
                                RefusalCodeV1::R1,
                                crate::infoset_v1::export::R1_SAME_NAME_HAND_REVEAL_DETAIL,
                                &label,
                            );
                        }
                    }
                }
            } else {
                check_alike(&games.each_ref(), &lists, viewer, &label);
            }
        }
    }
}

/// A failed payment returns the first copy without a committed move. Cast
/// it, bounce it, then discard it or the other copy at cleanup.
fn withdrawn_cleanup(
    me: PlayerId,
    name: &str,
    other_copy: bool,
    other_hand: bool,
) -> (GameState, [Vec<u16>; 2]) {
    let chain = "Chain of Vapor";
    let mut mine = ["Forest"; 12];
    mine[..3].copy_from_slice(&[name, chain, BOLT]);
    mine[if other_copy { 3 } else { 11 }] = name;
    let mut theirs = ["Island"; 12];
    theirs[if other_hand { 4 } else { 11 }] = "Mountain";
    let (mut game, lists) = deal(me, &mine, &theirs);
    let first = in_hand(&game, me, name);
    let blue = [(ManaColor::U, 1)];
    let mana = if name == TALENT { &blue } else { &ONE };
    withdraw(&mut game, me, first, mana);
    cast(&mut game, me, first, mana, &[]);
    let path = if name == TALENT {
        let bolt = in_hand(&game, me, BOLT);
        put(&mut game, bolt, Zone::Graveyard);
        let cost = [(ManaColor::U, 1), (ManaColor::C, 3)];
        activate(&mut game, me, first, &cost, &[bolt]);
        "/standard_v1/class_levels"
    } else {
        "/eternal_v1/lurrus/needle_names"
    };
    let bounce = in_hand(&game, me, chain);
    cast(&mut game, me, bounce, &blue, &[first]);
    assert_eq!(game.objects.get(first).zone, Zone::Hand);
    for _ in 0..4 {
        propose_and_commit(&mut game, ProposedEvent::draw(me));
    }
    assert_eq!(game.players[me.index()].hand.len(), 8);
    let discard = all_in_hand(&game, me, name)
        .into_iter()
        .find(|&id| (id != first) == other_copy)
        .unwrap();
    for _ in 0..60 {
        let decision = advance_until_decision(&mut game);
        if matches!(decision, Decision::Discard { count: 1, .. }) {
            assert_eq!(game.step, crate::state::Step::Cleanup);
            act(&mut game, Action::Discard(vec![discard])).unwrap();
            break;
        }
        act(&mut game, reply(&decision, &[])).unwrap();
    }
    assert_eq!(game.objects.get(discard).zone, Zone::Graveyard);
    assert!(discard_rows(&game).iter().any(|&(_, _, id)| id == discard));
    assert_eq!(rows_at(&game, path), 1);
    (game, lists)
}

#[test]
fn issue1750_a_withdrawn_cast_hides_the_second_copy_at_cleanup() {
    for me in BOTH {
        for name in ["Pithing Needle", TALENT] {
            let (first, lists) = withdrawn_cleanup(me, name, false, false);
            let second = withdrawn_cleanup(me, name, true, false).0;
            for (mode, export) in EXPORT_MODES {
                let at = format!("{name}, {me:?}, {mode}");
                for game in [&first, &second] {
                    let out = export(&token_input(game, me.opponent(), &lists));
                    assert_export_refused(out, RefusalCodeV1::R2, WITHDRAWN_DETAIL, &at);
                    if mode == "reveal_v4" {
                        continue;
                    }
                    let mut legacy = game.clone();
                    legacy.reveal_meaning_v3 = Default::default();
                    let out = export(&token_input(&legacy, me.opponent(), &lists));
                    // Version 1 walks the discard before even Talent's class level.
                    if mode == "v1" {
                        assert_export_refused(out, RefusalCodeV1::R2, DISCARD_DETAIL, &at);
                    } else {
                        assert_export_refused(
                            out,
                            RefusalCodeV1::R1,
                            crate::infoset_v1::export::R1_SAME_NAME_HAND_REVEAL_DETAIL,
                            &at,
                        );
                    }
                }
            }
            // The owner sees the other copy in hand. Hold that fact fixed
            // and swap a land between the opponent's hand and library.
            for (other, game) in [(false, &first), (true, &second)] {
                let alternate = withdrawn_cleanup(me, name, other, true).0;
                for state in [game, &alternate] {
                    assert_export_refused(
                        export_v1_default(&token_input(state, me, &lists)),
                        RefusalCodeV1::R2,
                        DISCARD_DETAIL,
                        &format!("{name}, owner {me:?}, v1"),
                    );
                }
                for (mode, export) in &EXPORT_MODES[1..] {
                    let read = |state| export(&token_input(state, me, &lists)).map(|out| out.bytes);
                    assert!(read(game) == read(&alternate), "{name}, {me:?}, {mode}");
                }
            }
        }
    }
}
