//! Small games with made-up decks, compared like the games of the panel. They
//! run with every full run of the tests.

use super::*;
use crate::card_def::card_id_by_name;
use crate::cube_draft_v1::{
    derive_seed, play_strict_dealt_game_tallied_v2, uniform_index, GameCaps, GameEnd, SeedStream,
};
use crate::limited_session_v1::LIMITED_PUBLIC_SHROUD_SCHEMA_V1;
use crate::rl::{
    ActionSemanticV1 as Action,
    PlayerSeatV1::{P0, P1},
    TargetRefV1,
    ZoneIndependentStepV1::Upkeep,
};
use crate::rl_session::CubeDealtResetV2;

const SEED: u64 = 1342;
/// Cards that show a hand or bring a card back to one, and a card that reads
/// the number of draws.
const HANDS: &[(&str, usize)] = &[
    ("Swamp", 16),
    ("Thoughtseize", 4),
    ("Inquisition of Kozilek", 4),
    ("Metamorphosis Fanatic", 4),
    ("Dark Ritual", 4),
    ("Nantuko Shade", 4),
    ("Recurring Nightmare", 4),
];
const RECALL: &str = "Ancestral Recall";
const FANATIC: &str = "Metamorphosis Fanatic";
const DELTA: &str = "Polluted Delta";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("no card {name}"))
}

fn game(starter: usize, seed: u64, decks: [&[(&str, usize)]; 2]) -> Game {
    let list = |seat: usize| {
        let cards = decks[seat].iter();
        let copies = |&(name, count): &(&str, usize)| std::iter::repeat_n(id(name), count);
        let mut mainboard: Vec<u16> = cards.flat_map(copies).collect();
        mainboard.sort_unstable();
        assert_eq!(mainboard.len(), 40);
        ExpandedDeckListV1 {
            label: format!("made-up-{seat}"),
            mainboard,
            sideboard: Vec::new(),
        }
    };
    Game {
        index: starter,
        seed,
        decks: [list(0), list(1)],
    }
}

/// The first seed whose two shuffled decks, hand first, are what `wanted` says.
fn seed_with(game: &Game, wanted: impl Fn([&[u16]; 2]) -> bool) -> u64 {
    (0..65_536)
        .find(|&seed| {
            let mut words = SplitMix64::seed(seed);
            let decks = game.decks.each_ref();
            let dealt = decks.map(|deck| crate::rl::shuffled(&deck.mainboard, &mut words));
            wanted(dealt.each_ref().map(Vec::as_slice))
        })
        .expect("no seed deals this")
}

/// The row with the lowest rank. `rank` leaves out the rows that a script
/// doesn't want.
fn scripted(decision: &RlSessionDecisionV1, rank: impl Fn(&Action) -> Option<usize>) -> usize {
    let rows = decision.legal_actions.iter().enumerate();
    rows.filter_map(|(index, row)| Some((rank(&row.semantic)?, index)))
        .min()
        .unwrap_or_else(|| panic!("the script knows no row of {:?}", decision.legal_actions))
        .1
}

/// The game server of client matches and pilots with the trainer's session.
fn open_on_client_matches(game: &Game) -> Result<Pair, Stop> {
    let server = LimitedJsonlServerV1::new_for_cube_dealt_v2();
    let request = game.request(LIMITED_PUBLIC_SHROUD_SCHEMA_V1);
    Pair::open_on(server, &request, game.episode())
}

#[test]
fn issue1342_by_name_openings_match_with_and_without_mulligans() {
    for starter in [0, 1] {
        for mulligans in [[0, 0], [1, 0], [0, 1], [1, 1], [2, 1]] {
            let game = game(starter, SEED, [HANDS; 2]);
            let mut random = panel_picks(game.seed);
            let mut opened = false;
            let row = play(&game, Pair::open(&game), |pair, decision| {
                let surface = &decision.observation.projection.surface;
                let london = matches!(
                    decision.legal_actions[0].semantic,
                    Action::ChooseLondonMulligan { .. } | Action::ChooseLondonBottom { .. }
                );
                if !london && !opened {
                    opened = true;
                    assert_eq!((surface.turn, surface.phase), (1, Upkeep));
                    assert_eq!(surface.active_player, [P0, P1][starter]);
                    for state in [pair.census_state(), pair.trainer.game_state()] {
                        for (player, taken) in state.players.iter().zip(mulligans) {
                            assert_eq!(player.hand.len(), 7 - taken);
                            assert_eq!(player.draws_this_turn, 0);
                        }
                    }
                }
                if surface.turn == 3 {
                    return None;
                }
                let answer = decision.legal_actions.iter().position(|row| {
                    let Action::ChooseLondonMulligan {
                        actor,
                        mulligan_count,
                        mulligan,
                    } = row.semantic
                    else {
                        return false;
                    };
                    let wanted = mulligans[usize::from(actor == P1)];
                    mulligan == (usize::from(mulligan_count) < wanted)
                });
                answer.or_else(|| random(pair, decision))
            });
            assert!(opened);
            assert_eq!(row["result"], "prefix", "{starter} {mulligans:?}: {row}");
        }
    }
}

/// The starter's Ancestral Recall is the first draw of turn one. Its first
/// card asks for a decision only if no opening card counted as drawn.
#[test]
fn issue1342_by_name_first_draw_of_turn_one_matches_for_either_player() {
    for (starter, drawer) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let mut decks = [vec![], vec![]];
        decks[starter].push((RECALL, 1));
        decks[drawer].push((FANATIC, 1));
        for deck in &mut decks {
            deck.push(("Island", 40 - deck.len()));
        }
        let mut game = game(starter, 0, decks.each_ref().map(Vec::as_slice));
        let (recall, fanatic) = (id(RECALL), id(FANATIC));
        game.seed = seed_with(&game, |dealt| {
            dealt[starter][..7].contains(&recall) && dealt[drawer][7] == fanatic
        });
        let drawing = [P0, P1][drawer];
        let script = |decision: &RlSessionDecisionV1| {
            scripted(decision, |row| match row {
                Action::ChooseLondonMulligan {
                    mulligan: false, ..
                } => Some(0),
                Action::PlayLand { .. } => Some(1),
                Action::CastSpell { source, .. } if source.card_db_id == recall => Some(2),
                Action::ChooseTarget {
                    target: TargetRefV1::Player { player },
                    ..
                } if *player == drawing => Some(3),
                Action::Pass { .. } => Some(4),
                _ => None,
            })
        };

        let mut offered_at = None;
        for option in [0, 1] {
            let mut offer: Option<u64> = None;
            let mut random = panel_picks(game.seed);
            let row = play(&game, Pair::open(&game), |pair, decision| {
                if let Some(step) = offer {
                    // Go on far enough to see the other draws and the choice.
                    let go_on = decision.step < step + 12;
                    return if go_on { random(pair, decision) } else { None };
                }
                let first = &decision.legal_actions[0].semantic;
                let Action::ChooseEffectOption { actor, source, .. } = first else {
                    return Some(script(decision));
                };
                assert_eq!((*actor, source.card_db_id), (drawing, fanatic));
                assert_eq!(decision.legal_actions.len(), 2);
                assert_eq!(decision.observation.projection.surface.turn, 1);
                for state in [pair.census_state(), pair.trainer.game_state()] {
                    assert_eq!(state.players[drawer].draws_this_turn, 1);
                }
                offer = Some(decision.step);
                Some(option)
            });
            assert_eq!(row["result"], "prefix", "{starter} {drawer}: {row}");
            offered_at = offer;
        }

        // Client matches count the opening cards, so nothing is offered there.
        // The comparison stops at the very same step.
        let pair = open_on_client_matches(&game);
        let row = play(&game, pair, |_, decision| Some(script(decision)));
        assert_eq!(row["result"], "divergence", "{row}");
        assert_eq!(row["step"], json!(offered_at.unwrap()));
        let field = if starter == drawer {
            "legal_actions"
        } else {
            "acting_player"
        };
        assert_eq!(row["field"], field, "{row}");
    }
}

/// A search lists the library's cards in an order that tells nothing about
/// their places. Client matches list them as they lie.
#[test]
fn issue1342_by_name_library_search_matches_for_either_starter() {
    let lands = [
        (DELTA, 4),
        ("Island", 14),
        ("Swamp", 14),
        ("Underground Sea", 4),
        ("Watery Grave", 4),
    ];
    for starter in [0, 1] {
        let mut game = game(starter, 0, [&lands; 2]);
        let delta = id(DELTA);
        game.seed = seed_with(&game, |dealt| dealt[starter][..7].contains(&delta));
        let script = |decision: &RlSessionDecisionV1| {
            scripted(decision, |row| match row {
                Action::ChooseLondonMulligan {
                    mulligan: false, ..
                } => Some(0),
                Action::ActivateAbility { source, .. } if source.card_db_id == delta => Some(1),
                Action::PlayLand { source, .. } if source.card_db_id == delta => Some(2),
                Action::Pass { .. } => Some(3),
                _ => None,
            })
        };

        let mut search: Option<u64> = None;
        let mut random = panel_picks(game.seed);
        let row = play(&game, Pair::open(&game), |pair, decision| {
            if let Some(step) = search {
                let go_on = decision.step < step + 12;
                return if go_on { random(pair, decision) } else { None };
            }
            let rows = &decision.legal_actions;
            if !matches!(rows[0].semantic, Action::ChooseEffectTarget { .. }) {
                return Some(script(decision));
            }
            assert!(rows.len() > 4, "{rows:?}");
            search = Some(decision.step);
            // Never the first card, whatever the order is.
            Some(rows.len() / 2)
        });
        assert_eq!(row["result"], "prefix", "{starter}: {row}");

        let pair = open_on_client_matches(&game);
        let row = play(&game, pair, |_, decision| Some(script(decision)));
        assert_eq!(row["result"], "divergence", "{row}");
        assert_eq!(row["step"], json!(search.unwrap()));
        assert_eq!(row["field"], "legal_actions", "{row}");
    }
}

#[test]
fn issue1342_by_name_whole_games_match_with_known_cards_for_both_players() {
    let mut with_known_cards = [0; 2];
    for index in 0..6 {
        let game = game(index, SEED + index as u64, [HANDS; 2]);
        let mut random = panel_picks(game.seed);
        let row = play(&game, Pair::open(&game), |pair, decision| {
            let hands = &decision.observation.known_hand_cards;
            if let Some(owner) = hands.iter().position(|cards| !cards.is_empty()) {
                // One known card without its name or with another number.
                let [census, trainer] = views(pair);
                for (part, value) in [
                    ("card_name", json!("")),
                    ("stable/card_db_id", json!(u16::MAX)),
                ] {
                    let mut other = census.clone();
                    let place = format!("/known_hand_cards/{owner}/0/{part}");
                    *other.pointer_mut(&place).unwrap() = value;
                    let seen = difference(&AT_EACH_DECISION, &other, &trainer);
                    assert_eq!(seen, Some("known_hand_cards"), "{part}");
                }
            }
            random(pair, decision)
        });
        assert_eq!(row["result"], "match", "{row}");
        assert_eq!(row["paths"], expected_paths());
        for (seat, total) in with_known_cards.iter_mut().enumerate() {
            *total += row["decisions_with_known_cards"][seat].as_u64().unwrap();
        }
    }
    assert!(with_known_cards.iter().all(|&seen| seen > 0));
}

/// The census's own entry point and this check play the same games.
#[test]
fn issue1342_by_name_pair_plays_the_census_games() {
    let caps = GameCaps {
        max_decisions: LIMIT + 1,
        max_physical_decisions: LIMIT,
        max_policy_steps: LIMIT,
        max_stack_objects: None,
    };
    for seed in SEED..SEED + 3 {
        let game = game(0, derive_seed(seed, SeedStream::GameEnv, 0), [HANDS; 2]);
        let decks = game.decks.each_ref();
        let decks = decks.map(|deck| deck_from_sorted(&deck.mainboard));
        let (record, tally, reset) =
            play_strict_dealt_game_tallied_v2(decks.each_ref(), seed, EPISODE as usize, &caps);
        assert_eq!(reset, CubeDealtResetV2::ConfirmedByNameV2);

        let mut words = SplitMix64::seed(derive_seed(seed, SeedStream::GameActions, 0));
        let row = play(&game, Pair::open(&game), |_, decision| {
            Some(uniform_index(&mut words, decision.legal_actions.len()))
        });
        assert_eq!(row["result"], "match", "{row}");
        assert_eq!(row["decisions_compared"], record.decisions);
        let end = &row["terminal"];
        assert_eq!(end["policy_step_count"], json!(tally.policy_steps));
        assert_eq!(
            end["physical_decision_count"],
            json!(tally.physical_decisions)
        );
        assert_eq!(end["terminal_code"], "natural_game_over");
        match record.end {
            GameEnd::Natural {
                winner_seat,
                reason,
            } => {
                assert_eq!(end["winner"], json!(winner_seat.map(|seat| [P0, P1][seat])));
                assert_eq!(end["terminal_reason"], reason);
            }
            other => panic!("seed {seed} ends with {other:?}"),
        }
    }
}

/// Both sides of `pair` at its live decision.
fn views(pair: &Pair) -> [Value; 2] {
    let LimitedReplyBodyV1::Decision { decision } = &pair.reply.body else {
        panic!("no live decision");
    };
    let FastActorResponseV1::Decision(d) = pair.trainer.current_response() else {
        panic!("no live decision of the trainer");
    };
    [
        census_view(decision, pair.census_state()),
        trainer_view(&pair.trainer, d).unwrap().0,
    ]
}

fn field_names(view: &Value) -> BTreeSet<&str> {
    view.as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

/// Each of `names` changed or missing alone, on either side or on both.
fn sees_each_name(names: &[&'static str], sides: &[Value; 2]) {
    let found = |sides: &[Value; 2]| difference(names, &sides[0], &sides[1]);
    assert_eq!(found(sides), None);
    for &name in names {
        let mut without = sides.clone();
        for side in [0, 1] {
            let mut changed = sides.clone();
            changed[side][name] = json!({"was": changed[side][name]});
            assert_eq!(found(&changed), Some(name));
            let mut missing = sides.clone();
            for sides in [&mut missing, &mut without] {
                sides[side].as_object_mut().unwrap().remove(name).unwrap();
            }
            assert_eq!(found(&missing), Some(name));
        }
        assert_eq!(found(&without), Some(name));
    }
}

#[test]
fn issue1342_by_name_check_sees_each_change_of_a_decision() {
    let game = game(1, SEED, [HANDS; 2]);
    let mut pair = Pair::open(&game).map_err(|(_, text)| text).unwrap();
    let sides = views(&pair);
    for side in &sides {
        assert_eq!(field_names(side), BTreeSet::from(AT_EACH_DECISION));
    }
    sees_each_name(&AT_EACH_DECISION, &sides);

    // Rows in another order, and one row with another id, index or meaning.
    let [census, trainer] = &sides;
    let differs = |census: &Value| difference(&AT_EACH_DECISION, census, trainer);
    let mut swapped = census.clone();
    swapped["legal_actions"].as_array_mut().unwrap().swap(0, 1);
    assert_eq!(differs(&swapped), Some("legal_actions"));
    for (part, value) in [
        ("stable_id", json!("legal-action-v5:0000000000000000")),
        ("selected_index", json!(9)),
        ("semantic", json!({"kind": "pass"})),
    ] {
        let mut other = census.clone();
        assert_ne!(other["legal_actions"][1][part], value);
        other["legal_actions"][1][part] = value;
        assert_eq!(differs(&other), Some("legal_actions"), "{part}");
    }

    // An empty list isn't the same as no list, and one more known card counts
    // even if its name is known already.
    assert_eq!(census["known_hand_cards"], json!([[], []]));
    assert_eq!(census["hand_knowledge"], json!([[[], []], [[], []]]));
    let mut none = census.clone();
    none["known_hand_cards"][1] = json!(null);
    assert_eq!(differs(&none), Some("known_hand_cards"));
    let LimitedReplyBodyV1::Decision { decision } = &mut pair.reply.body else {
        panic!("no live decision");
    };
    let mut state = pair.server.game_state_for_test().unwrap().clone();
    let swamps: Vec<_> = {
        let hand = state.players[0].hand.iter().copied();
        hand.filter(|&card| state.objects.get(card).card_def == id("Swamp"))
            .collect()
    };
    assert!(
        swamps.len() >= 2,
        "the hand of seed {SEED} has too few Swamps"
    );
    let mut seen = vec![json!([])];
    for &card in &swamps[..2] {
        state
            .reveal_distinct_hand_card(PlayerId::P1, PlayerId::P0, card)
            .unwrap();
        let view = census_view(decision, &state);
        assert_eq!(differs(&view), Some("hand_knowledge"));
        let known = view["hand_knowledge"][1][0].clone();
        assert_eq!(known.as_array().unwrap().len(), seen.len());
        assert!(!seen.contains(&known));
        seen.push(known);
    }
    let shown = decision.observation.own_hand[0].clone();
    decision.observation.known_hand_cards[0].push(shown);
    let view = census_view(decision, pair.server.game_state_for_test().unwrap());
    assert_eq!(differs(&view), Some("known_hand_cards"));
}

#[test]
fn issue1342_by_name_check_sees_each_change_of_an_ending() {
    let game = game(1, SEED, [HANDS; 2]);
    let limited = |census: u64, trainer: u64| {
        let mut request = game.request(LIMITED_LONDON_HANDOFF_SCHEMA_V1);
        request["max_policy_steps"] = json!(census);
        let mut episode = game.episode();
        episode["max_policy_steps"] = json!(trainer);
        let server = LimitedJsonlServerV1::new_for_dealt_census_v3();
        let pair = Pair::open_on(server, &request, episode);
        play(&game, pair, panel_picks(game.seed))
    };
    // A game that a limit ends on both sides is a match, with its ending. It
    // ends before a decision whose parts don't all fit under the limit.
    let row = limited(20, 20);
    assert_eq!(row["result"], "match", "{row}");
    let end = &row["terminal"];
    let steps = &end["policy_step_count"];
    assert!((1..=20).contains(&steps.as_u64().unwrap()));
    assert_eq!(steps, &row["decisions_compared"]);
    assert_eq!(end["terminal_classification"], "truncated");
    assert_eq!(field_names(end), BTreeSet::from(AT_THE_END));
    sees_each_name(&AT_THE_END, &[end.clone(), end.clone()]);
    // One that ends on one side only isn't.
    for (census, trainer) in [(20, LIMIT), (LIMIT, 20)] {
        let row = limited(census, trainer);
        assert_eq!(row["result"], "divergence", "{row}");
        assert_eq!(
            (&row["field"], &row["step"]),
            (&json!("response_kind"), steps)
        );
        assert_eq!(&row["decisions_compared"], steps);
    }
}

#[test]
fn issue1342_by_name_pair_refuses_any_other_path() {
    let game = game(0, SEED, [HANDS; 2]);
    let refused = |server: LimitedJsonlServerV1, schema: u32, episode: Value| -> Option<Stop> {
        let pair = Pair::open_on(server, &game.request(schema), episode);
        pair.and_then(Pair::checked).err()
    };
    let census = LimitedJsonlServerV1::new_for_dealt_census_v3;
    assert!(refused(census(), 7, game.episode()).is_none());
    // The same interface with the older hand rule, and client matches.
    let older_rule = LimitedJsonlServerV1::new_with_london_handoff_v1();
    let client_matches = LimitedJsonlServerV1::new_for_cube_dealt_v2();
    for (server, schema) in [(older_rule, 7), (client_matches, 5)] {
        let (side, text) = refused(server, schema, game.episode()).unwrap();
        assert_eq!(side, "paths", "{text}");
    }
    for option in ["hand_knowledge_by_name_v2", "flat_v9"] {
        let mut episode = game.episode();
        episode.as_object_mut().unwrap().remove(option).unwrap();
        let (side, text) = refused(census(), 7, episode).unwrap();
        assert_eq!(side, "paths", "{text}");
    }
    // Such a game has no decision, and an error for a row.
    let stop = ("paths", "made up".to_owned());
    let row = play(&game, Err(stop), |_, _| panic!("there is no decision"));
    assert_eq!(row["result"], "error");
    assert_eq!(
        (&row["side"], &row["decisions_compared"]),
        (&json!("paths"), &json!(0))
    );
}

/// The report that both paired checks share.
#[test]
fn issue1342_paired_run_fails_unless_every_game_matches() {
    let run = PairedRunV1 {
        first_seed: 1,
        threads: 2,
        seeds: CUBE_SEED_LOCK_V1.admit_open(1, 4).unwrap(),
        out: None,
    };
    let row = |result: &str| json!({"result": result, "decisions_compared": 5});
    let passes = |rows: &[Value]| {
        let report = || {
            let summary = run.summary("made up", rows);
            run.finish(&summary, &summary);
        };
        catch_unwind(AssertUnwindSafe(report)).is_ok()
    };
    let rows = run.rows(|_| row("match"));
    assert!(passes(&rows));
    let summary = run.summary("made up", &rows);
    assert_eq!(summary["counts_by_result"], json!({"match": 4}));
    assert_eq!(summary["counts_by_starter"], json!({"0": 2, "1": 2}));
    assert_eq!(summary["total_decisions_compared"], 20);

    assert!(!passes(&rows[..3]), "a game is missing");
    for result in ["divergence", "error", "prefix"] {
        let rows = run.rows(|index| row(if index == 2 { result } else { "match" }));
        assert!(!passes(&rows), "{result}");
    }
    let rows = run.rows(|index| {
        assert_ne!(index, 2, "made up");
        row("match")
    });
    assert_eq!(
        (&rows[2]["result"], &rows[2]["index"]),
        (&json!("panic"), &json!(2))
    );
    assert!(!passes(&rows));
}
