//! Small games with made-up decks, compared like the games of the panel. They
//! run with every full run of the tests.

use super::*;
use crate::card_def::card_id_by_name;
use crate::cube_draft_v1::{
    derive_seed, play_strict_dealt_game_tallied_v2, uniform_index, GameCaps, GameEnd, SeedStream,
};
use crate::limited_session_v1::{
    LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1, LIMITED_PUBLIC_SHROUD_SCHEMA_V1,
};
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::{
    policy_legal_action_candidates_canonical_effects_v1, policy_observation_extensions_cube_v1,
    ActionSemanticV1 as Action,
    PlayerSeatV1::{P0, P1},
    TargetRefV1,
    ZoneIndependentStepV1::Upkeep,
};
use crate::rl_session::CubeDealtResetV2;
use std::io::Write as _;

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
/// Lands of which a player often has two that are the same legend.
const LEGENDS: &[(&str, usize)] = &[("Karakas", 4), ("Tolarian Academy", 4), ("Plains", 32)];
/// Decks for the net: legends, searches, a Ward paid with life, copies, a
/// creature that makes others attack, menace, and choices as a card enters.
const NET: [&[(&str, usize)]; 5] = [
    &[
        ("Sedgemoor Witch", 4),
        ("Phantasmal Image", 4),
        ("Vampiric Tutor", 4),
        ("Brainstorm", 4),
        ("Dark Ritual", 4),
        ("Reanimate", 2),
        ("Polluted Delta", 4),
        ("Underground Sea", 4),
        ("Karakas", 2),
        ("Otawara, Soaring City", 2),
        ("Swamp", 4),
        ("Island", 2),
    ],
    &[
        ("Lightning Bolt", 4),
        ("Chain Lightning", 4),
        ("Swords to Plowshares", 4),
        ("Ragavan, Nimble Pilferer", 4),
        ("Goblin Rabblemaster", 4),
        ("Adeline, Resplendent Cathar", 2),
        ("Arid Mesa", 4),
        ("Plateau", 4),
        ("Karakas", 4),
        ("Mountain", 3),
        ("Plains", 3),
    ],
    &[
        ("Phyrexian Metamorph", 4),
        ("Emry, Lurker of the Loch", 4),
        ("Tishana's Tidebinder", 4),
        ("Manifold Key", 4),
        ("Painter's Servant", 2),
        ("Mox Diamond", 2),
        ("Tinker", 2),
        ("Tolarian Academy", 4),
        ("Flooded Strand", 4),
        ("Island", 10),
    ],
    &[
        ("Green Sun's Zenith", 4),
        ("Natural Order", 4),
        ("Questing Beast", 4),
        ("Endurance", 4),
        ("Generous Ent", 4),
        ("Llanowar Elves", 2),
        ("Gaea's Cradle", 4),
        ("Windswept Heath", 4),
        ("Misty Rainforest", 2),
        ("Boseiju, Who Endures", 2),
        ("Forest", 6),
    ],
    &[
        ("Show and Tell", 4),
        ("Griselbrand", 4),
        ("Sneak Attack", 2),
        ("Phyrexian Metamorph", 2),
        ("Demonic Tutor", 4),
        ("Lightning Bolt", 4),
        ("Sedgemoor Witch", 2),
        ("Shelldock Isle", 4),
        ("Scalding Tarn", 4),
        ("Volcanic Island", 4),
        ("Underground Sea", 2),
        ("Karakas", 4),
    ],
];
const GUIDE: &str = "Guide of Souls";
const INFESTATION: &str = "Pest Infestation";
const EXPLOSIVES: &str = "Engineered Explosives";
const PEST: &str = "Pest Token";
/// Two Guides see four Pests enter at once, twice. Then the Explosives destroy
/// all eight Pests at once.
const PESTS: &[(&str, usize)] = &[
    (GUIDE, 4),
    (INFESTATION, 4),
    (EXPLOSIVES, 4),
    ("Plains", 14),
    ("Forest", 14),
];
const ISLANDS: &[(&str, usize)] = &[("Island", 40)];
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

/// The census's own server, with a limit of decisions for either side.
fn open_with_limits(game: &Game, [census, trainer]: [u64; 2]) -> Result<Pair, Stop> {
    let mut request = game.request(LIMITED_LONDON_HANDOFF_SCHEMA_V1);
    request["max_policy_steps"] = json!(census);
    let mut episode = game.episode();
    episode["max_policy_steps"] = json!(trainer);
    let server = LimitedJsonlServerV1::new_for_dealt_census_v3();
    Pair::open_on(server, &request, episode)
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

/// The object numbers of a legend menu's permanents, in its order.
fn legends(decision: &RlSessionDecisionV1) -> Option<Vec<u32>> {
    let rows = decision.legal_actions.iter();
    rows.map(|row| match &row.semantic {
        Action::ChooseLegendPermanent { keep, .. } => Some(keep.arena_id),
        _ => None,
    })
    .collect()
}

/// Plays a land every turn, the legend with the highest number first. So the
/// legends of an opening hand arrive against their numbers. Which one stays is
/// random.
fn legend_picks(seed: u64) -> impl FnMut(&Pair, &RlSessionDecisionV1) -> Option<usize> {
    let mut random = panel_picks(seed);
    let plains = id("Plains");
    move |pair, decision| {
        if legends(decision).is_some() {
            return random(pair, decision);
        }
        let rows = decision.legal_actions.iter().enumerate();
        let highest = rows.filter_map(|(index, row)| match &row.semantic {
            Action::PlayLand { source, .. } if source.card_db_id != plains => {
                Some((source.arena_id, index))
            }
            _ => None,
        });
        if let Some((_, index)) = highest.max() {
            return Some(index);
        }
        Some(scripted(decision, |row| match row {
            Action::ChooseLondonMulligan {
                mulligan: false, ..
            } => Some(0),
            Action::PlayLand { .. } => Some(1),
            Action::Pass { .. } => Some(2),
            _ => Some(3),
        }))
    }
}

/// A legend menu follows the battlefield. The interface's older modes follow
/// the object numbers: they part from the trainer at the first menu on which
/// the two orders differ, and in nothing but the order.
#[test]
fn issue1342_by_name_legend_menus_match_and_older_modes_keep_their_order() {
    let karakas = id("Karakas");
    let mut by_place = [0; 2];
    for index in 0..2 {
        let mut game = game(index, 0, [LEGENDS; 2]);
        // Both players begin with two of the same legend.
        game.seed = seed_with(&game, |dealt| {
            dealt.iter().all(|deck| {
                let hand = deck[..7].iter();
                hand.filter(|&&card| card == karakas).count() >= 2
            })
        });
        let mut picks = legend_picks(game.seed);
        let mut first = None;
        let row = play(&game, Pair::open(&game), |pair, decision| {
            if legends(decision).is_some_and(|keeps| !keeps.is_sorted()) {
                by_place[usize::from(decision.acting_player == P1)] += 1;
                first = first.or(Some(decision.step));
            }
            picks(pair, decision)
        });
        assert_eq!(row["result"], "match", "{row}");
        assert_eq!(row["renamed_trigger_rows"], 0);
        let first = first.expect("every legend menu follows the numbers");

        for (server, schema) in [
            (
                LimitedJsonlServerV1::new_with_canonical_effect_rows_v1(),
                LIMITED_CANONICAL_EFFECT_ROWS_SCHEMA_V1,
            ),
            (
                LimitedJsonlServerV1::new_with_london_handoff_v1(),
                LIMITED_LONDON_HANDOFF_SCHEMA_V1,
            ),
        ] {
            let mut episode = game.episode();
            let options = episode.as_object_mut().unwrap();
            options.remove("hand_knowledge_by_name_v2").unwrap();
            let pair = Pair::open_on(server, &game.request(schema), episode);
            let row = play(&game, pair, legend_picks(game.seed));
            assert_eq!(row["result"], "divergence", "{schema}: {row}");
            assert_eq!(row["step"], json!(first), "{schema}: {row}");
            assert_eq!(row["field"], "legal_actions", "{schema}: {row}");
            assert_eq!(row["same_multiset"], true, "{schema}: {row}");
        }
    }
    assert!(by_place.iter().all(|&menus| menus > 0), "{by_place:?}");
}

/// The kind of the live menu if the older hand rule would list it otherwise.
fn other_order(pair: &Pair) -> Option<&'static str> {
    let (origin, stored) = pair.trainer.current_origin_and_candidates_v9()?;
    let legend = matches!(stored[0].semantic, Action::ChooseLegendPermanent { .. });
    let effect = stored.iter().any(|row| {
        matches!(
            row.semantic,
            Action::ChooseEffectOption { .. }
                | Action::ChooseEffectTarget { .. }
                | Action::FinishEffectSelection { .. }
        )
    });
    if !legend && !effect {
        return None;
    }
    let mut state = pair.census_state().clone();
    state.hand_knowledge_by_name_v2 = false;
    // Only a combat scan's answers depend on the surface.
    let surface = PolicySurfaceV5::new_for_session();
    let older =
        policy_legal_action_candidates_canonical_effects_v1(origin, &surface, &state).unwrap();
    let older = older.iter().map(|row| &row.record.semantic);
    if older.eq(stored.iter().map(|row| &row.semantic)) {
        return None;
    }
    let actor = origin.actor(&state).unwrap();
    Some(if legend {
        "legend"
    } else if policy_observation_extensions_cube_v1(&state, actor).is_err() {
        "effect under a Ward paid with life"
    } else {
        "search between equal cards"
    })
}

/// Eight random games of the deck `first` against each deck, with either
/// starter. A position that the trainer can't describe ends its game.
fn net(first: usize) {
    let mut seen: BTreeMap<&str, [u64; 2]> = BTreeMap::new();
    let (mut refused, mut failed) = (Vec::new(), Vec::new());
    let (mut decisions, mut renamed) = (0, 0);
    let games = 8 * NET.len();
    for number in 0..games {
        let decks = [NET[first], NET[number % NET.len()]];
        let seed = SEED + (games * first + number) as u64;
        let game = game(number / NET.len(), seed, decks);
        let mut random = panel_picks(game.seed);
        let pair = open_with_limits(&game, [1_500; 2]);
        let mut row = play(&game, pair, |pair, decision| {
            let rows = &decision.legal_actions;
            let forced = rows.len() == 1
                && matches!(
                    rows[0].semantic,
                    Action::ChooseAttackerInclusion { .. } | Action::ChooseBlockerInclusion { .. }
                );
            let kinds = [other_order(pair), forced.then_some("one combat answer")];
            for kind in kinds.into_iter().flatten() {
                seen.entry(kind).or_default()[usize::from(decision.acting_player == P1)] += 1;
            }
            random(pair, decision)
        });
        decisions += row["decisions_compared"].as_u64().unwrap();
        renamed += row["renamed_trigger_rows"].as_u64().unwrap();
        row.as_object_mut().unwrap().remove("paths");
        row["against"] = json!(number % NET.len());
        let error = row["error"].as_str().unwrap_or_default();
        if error.starts_with("the trainer's view is refused") {
            refused.push(row);
        } else if row["result"] != "match" {
            failed.push(row);
        }
    }
    let summary = json!({
        "deck": first,
        "games": games,
        "decisions": decisions,
        "renamed_trigger_rows": renamed,
        "failed": failed,
        "refused": refused,
        "in another order by player": seen,
    });
    // Past the capture, so that a passing run shows it too.
    let _ = writeln!(std::io::stderr(), "by-name net: {summary}");
    assert!(failed.is_empty(), "{summary}");
    assert!(refused.len() * 10 <= games, "{summary}");
}

#[test]
fn issue1342_by_name_net_witches_match() {
    net(0);
}

#[test]
fn issue1342_by_name_net_burn_matches() {
    net(1);
}

#[test]
fn issue1342_by_name_net_artifacts_match() {
    net(2);
}

#[test]
fn issue1342_by_name_net_green_matches() {
    net(3);
}

#[test]
fn issue1342_by_name_net_giants_match() {
    net(4);
}

/// A game in which the player `seat` puts eight triggers in order one by one:
/// twice those of two Guides, which stay, and at last those of eight Pests,
/// which are gone.
fn pest_game(seat: usize) -> Game {
    let mut decks = [ISLANDS; 2];
    decks[seat] = PESTS;
    let mut game = game(seat, 0, decks);
    let [guide, infestation, explosives, plains, forest] =
        [GUIDE, INFESTATION, EXPLOSIVES, "Plains", "Forest"].map(id);
    game.seed = seed_with(&game, |dealt| {
        let first = &dealt[seat][..14];
        let count = |card: u16| first.iter().filter(|&&other| other == card).count();
        let lands = [count(plains), count(forest)];
        count(guide) >= 2
            && count(infestation) >= 2
            && count(explosives) >= 1
            && lands.iter().all(|&lands| lands >= 3)
            && lands[0] + lands[1] >= 8
    });
    game
}

/// The plays of `pest_game`. The other player only plays lands.
fn pest_picks(seat: usize) -> impl FnMut(&Pair, &RlSessionDecisionV1) -> Option<usize> {
    let [guide, infestation, explosives, pest] = [GUIDE, INFESTATION, EXPLOSIVES, PEST].map(id);
    let basics = ["Plains", "Forest"].map(id);
    move |pair, decision| {
        let state = pair.census_state();
        let field = state.players[seat].battlefield.iter();
        let field: Vec<_> = field.map(|&card| state.objects.get(card)).collect();
        let mine = |card: u16| {
            field
                .iter()
                .filter(|object| object.card_def == card)
                .count()
        };
        let open = field.iter().filter(|object| !object.tapped);
        let open = open
            .filter(|object| basics.contains(&object.card_def))
            .count();
        let (guides, pests) = (mine(guide), mine(pest));
        Some(scripted(decision, |row| match row {
            Action::ChooseLondonMulligan {
                mulligan: false, ..
            }
            | Action::ChooseAttackerInclusion { include: false, .. }
            | Action::FinishTargetSelection { .. } => Some(0),
            // As many Plains as Forests.
            Action::PlayLand { source, .. } => Some(1 + mine(source.card_db_id)),
            Action::CastSpell { source, .. } => {
                let now = if source.card_db_id == guide {
                    guides < 2
                } else if source.card_db_id == infestation {
                    guides == 2 && pests < 8 && open >= 5
                } else {
                    pests == 8
                };
                now.then_some(50)
            }
            Action::ActivateAbility { source, .. } if source.card_db_id == explosives => {
                (pests == 8).then_some(50)
            }
            // X is 2 for the Infestation and 0 for the Explosives.
            Action::ChooseEffectOption {
                source,
                option_index,
                ..
            } => {
                let x = if source.card_db_id == infestation {
                    2
                } else {
                    0
                };
                (*option_index == x).then_some(50)
            }
            // The last trigger first.
            Action::ChooseTriggerOrderNext { trigger_index, .. } => Some(100 - trigger_index),
            Action::Pass { .. } => Some(200),
            _ => Some(201),
        }))
    }
}

/// For a trigger order that is asked one by one: how many of its rows are
/// triggers of a Pest.
fn pest_triggers(decision: &RlSessionDecisionV1) -> Option<usize> {
    let pest = id(PEST);
    let rows = decision.legal_actions.iter();
    let sources: Option<Vec<_>> = rows
        .map(|row| match &row.semantic {
            Action::ChooseTriggerOrderNext { source, .. } => Some(source.card_db_id),
            _ => None,
        })
        .collect();
    Some(sources?.into_iter().filter(|&card| card == pest).count())
}

#[test]
fn issue1342_by_name_vanished_trigger_sources_match_after_renaming() {
    for seat in [0, 1] {
        let game = pest_game(seat);
        let mut picks = pest_picks(seat);
        let (mut stayed, mut vanished) = (0, 0);
        let row = play(&game, Pair::open(&game), |pair, decision| {
            if let Some(gone) = pest_triggers(decision) {
                assert_eq!(decision.acting_player, [P0, P1][seat]);
                vanished += gone;
                stayed += decision.legal_actions.len() - gone;
            } else if vanished > 0 {
                return None;
            }
            picks(pair, decision)
        });
        assert_eq!(row["result"], "prefix", "{row}");
        // Eight rows, then seven, and so on. The Guides' orders come twice.
        assert_eq!((stayed, vanished), (72, 36));
        assert_eq!(row["renamed_trigger_rows"], json!(vanished));
    }
}

/// The new names can't hide a fault in such an order.
#[test]
fn issue1342_by_name_check_sees_each_change_of_a_trigger_order() {
    for seat in [0, 1] {
        let game = pest_game(seat);
        let mut pair = Pair::open(&game).map_err(|(_, text)| text).unwrap();
        let mut picks = pest_picks(seat);
        for vanished in [false, true] {
            let row = play_on(&game, &mut pair, |pair, decision| {
                let here = pest_triggers(decision).is_some_and(|gone| (gone > 0) == vanished);
                if here {
                    None
                } else {
                    picks(pair, decision)
                }
            });
            assert_eq!(row["result"], "prefix", "{row}");
            // Compares the live decision and stops there.
            let look = |pair: &mut Pair| play_on(&game, pair, |_, _| None);
            let fails = |pair: &mut Pair, field: &str| {
                let row = look(pair);
                assert_eq!(row["result"], "divergence", "{row}");
                assert_eq!(row["field"], field, "{row}");
                assert_eq!(row["decisions_compared"], 0);
            };

            // Two rows change places in the census's answer.
            let reply = pair.reply.clone();
            let LimitedReplyBodyV1::Decision { decision } = &mut pair.reply.body else {
                panic!("no live decision");
            };
            let rows = &mut decision.legal_actions;
            let [first, second] = [0, 1].map(|row: usize| rows[row].semantic.clone());
            rows[0] = make_legal_action_v5(0, second, None).unwrap();
            rows[1] = make_legal_action_v5(1, first, None).unwrap();
            fails(&mut pair, "trigger_order");
            pair.reply = reply;

            // The same in the trainer's stored rows, and only their actions.
            let trainer = pair.trainer.clone();
            pair.trainer.alter_current_v9(|_, rows| rows.swap(0, 1));
            fails(&mut pair, "trigger_order");
            pair.trainer = trainer.clone();
            pair.trainer.alter_current_v9(|_, rows| {
                let first = rows[0].policy_action.clone();
                rows[0].policy_action = std::mem::replace(&mut rows[1].policy_action, first);
            });
            fails(&mut pair, "trigger_order");
            pair.trainer = trainer.clone();

            // Another stored name: a fault if the player sees the source.
            pair.trainer.alter_current_v9(|_, rows| {
                let Action::ChooseTriggerOrderNext { source, .. } = &mut rows[0].semantic else {
                    panic!("not a trigger's row");
                };
                source.zone_change_count += 1;
            });
            if vanished {
                assert_eq!(look(&mut pair)["result"], "prefix");
            } else {
                fails(&mut pair, "trigger_order");
            }
            pair.trainer = trainer;
            assert_eq!(look(&mut pair)["result"], "prefix");
        }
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
        let pair = open_with_limits(&game, [census, trainer]);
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
