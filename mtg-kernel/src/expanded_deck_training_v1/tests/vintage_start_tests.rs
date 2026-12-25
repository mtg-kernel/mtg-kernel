//! The Vintage opening of a training episode (`"opening": "vintage-london-v1"`,
//! `docs/design/vintage_training_start_v1.md`): the value and its refusals,
//! the same deal as London v1, companions, cards outside the game, and the
//! first decisions that need them. Games run through the collector's own
//! session builder on small decks of registered cards.

use super::deck_format_tests::episode;
use super::{episode_session_v1, ExpandedDeckListV1, ExpandedEpisodeV1, PinnedFileV1};
use crate::card_def::card_id_by_name;
use crate::eternal_outside_game_v1::outside_the_game;
use crate::flat_policy_v2::FlatObjectGroupV2 as Group;
use crate::ids::{ObjectId, PlayerId};
use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;
use crate::policy_observation_v6::tests::put;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::{ActionWindowsV1, EngineWindowsV1};
use crate::rl::ActionSemanticV1 as Action;
use crate::rl_session::pauper_london_v1::{PauperMulliganModeV1, PauperOpeningV1};
use crate::rl_session::{FastActorDecisionV1, FastActorResponseV1, FastActorSessionV1};
use crate::sideboard::{DeckConfigurationV1, DeckFormatV1::Limited40V1};
use crate::state::{SplitMix64, Step, Zone};

const LURRUS: &str = "Lurrus of the Dream-Den";
const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
/// Fourteen sideboard cards of real Vintage lists.
const FOURTEEN: &[(&str, usize)] = &[
    ("Dismember", 3),
    ("Mindbreak Trap", 3),
    ("Grafdigger's Cage", 2),
    ("Portable Hole", 2),
    ("Pithing Needle", 1),
    ("Soul-Guide Lantern", 2),
    ("Force of Negation", 1),
];

pub(crate) fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("fixture card {name}"))
}

pub(crate) fn cards(counts: &[(&str, usize)]) -> Vec<u16> {
    let mut list: Vec<u16> = counts
        .iter()
        .flat_map(|&(name, count)| std::iter::repeat_n(id(name), count))
        .collect();
    list.sort_unstable();
    list
}

pub(crate) fn list(
    label: &str,
    main: &[(&str, usize)],
    side: &[(&str, usize)],
) -> ExpandedDeckListV1 {
    ExpandedDeckListV1 {
        label: label.into(),
        mainboard: cards(main),
        sideboard: cards(side),
    }
}

/// A real Vintage game's fields around `lists`, player zero starting.
pub(crate) fn vintage(lists: [ExpandedDeckListV1; 2]) -> ExpandedEpisodeV1 {
    let mut episode = episode(lists, true, Some(Limited40V1));
    episode.id = "vintage-start".into();
    episode.starting_player = 0;
    episode.opening = Some(PauperOpeningV1::VintageLondonV1);
    episode.cube_flat_action_contract = true;
    episode.flat_v9 = true;
    episode.hand_knowledge_by_name_v2 = true;
    episode.priority_windows = Some([EngineWindowsV1; 2]);
    episode.max_physical_decisions = 16_384;
    episode.max_policy_steps = 32_768;
    episode.max_stack_objects = Some(128);
    episode
}

/// Sixty cards whose permanents all cost two or less, and Lurrus with
/// fourteen other cards in the sideboard.
fn lurrus_deck() -> ExpandedDeckListV1 {
    let mut side = FOURTEEN.to_vec();
    side.push((LURRUS, 1));
    list("lurrus", &[("Swamp", 56), ("Mox Jet", 4)], &side)
}

fn plains_deck() -> ExpandedDeckListV1 {
    list("plains", &[("Plains", 60)], FOURTEEN)
}

pub(crate) fn start(episode: &ExpandedEpisodeV1) -> FastActorSessionV1 {
    episode_session_v1(episode, &episode.configurations().unwrap()).unwrap()
}

/// `start` for a fixture deck with more than four copies of a card, which no
/// registered list can have.
pub(crate) fn start_unregistered(episode: &ExpandedEpisodeV1) -> FastActorSessionV1 {
    let configs = episode.selected.each_ref().map(|deck| {
        DeckConfigurationV1::new_for_format_v1(
            deck.mainboard.clone(),
            deck.sideboard.clone(),
            episode.deck_format,
        )
        .unwrap()
    });
    episode_session_v1(episode, &configs).unwrap()
}

pub(crate) fn decision(game: &FastActorSessionV1) -> FastActorDecisionV1 {
    let FastActorResponseV1::Decision(d) = game.current_response() else {
        panic!(
            "expected a live decision, got {:?}",
            game.current_response()
        );
    };
    d
}

pub(crate) fn menu(game: &FastActorSessionV1) -> Vec<Action> {
    game.diagnostic_current_action_semantics().unwrap()
}

pub(crate) fn position(
    game: &FastActorSessionV1,
    select: impl Fn(&Action) -> bool,
) -> Option<usize> {
    menu(game).iter().position(select)
}

pub(crate) fn take(game: &mut FastActorSessionV1, index: usize) {
    let d = decision(game);
    game.step(d.episode_id, d.step, u32::try_from(index).unwrap())
        .unwrap();
}

pub(crate) fn choose(game: &mut FastActorSessionV1, select: impl Fn(&Action) -> bool) {
    let index = position(game, select).unwrap_or_else(|| panic!("menu {:?}", menu(game)));
    take(game, index);
}

fn keep(row: &Action) -> bool {
    matches!(
        row,
        Action::ChooseLondonMulligan {
            mulligan: false,
            ..
        }
    )
}

/// Both seats keep their opening hands.
pub(crate) fn keep_both(game: &mut FastActorSessionV1) {
    for _ in 0..2 {
        choose(game, keep);
    }
    assert!(!game.pauper_london_pending_v1());
}

/// Plays a land when one can be played, else passes, else takes the first
/// row, until `done`.
fn play_until(game: &mut FastActorSessionV1, done: impl Fn(&FastActorSessionV1) -> bool) {
    for _ in 0..600 {
        if done(game) {
            return;
        }
        let index = position(game, |row| matches!(row, Action::PlayLand { .. }))
            .or_else(|| position(game, |row| matches!(row, Action::Pass { .. })))
            .unwrap_or(0);
        take(game, index);
    }
    panic!("the fixture game did not reach its position");
}

fn at_main_of(game: &FastActorSessionV1, player: PlayerId) -> bool {
    let state = game.game_state();
    state.active_player == player
        && state.step == Step::Main1
        && state.stack.is_empty()
        && decision(game).acting_player == player.into()
}

pub(crate) fn tensor(game: &FastActorSessionV1) -> NativeFlatDecisionTensorV2 {
    crate::flat_policy_v6::tests::v9_tensors_v1(game).unwrap().1
}

/// Every number of `tensor`, floats by their bits.
pub(crate) fn numbers(tensor: &NativeFlatDecisionTensorV2) -> Vec<i64> {
    let floats = [
        &tensor.state,
        &tensor.object_features,
        &tensor.edge_features,
        &tensor.action_features,
        &tensor.action_ref_features,
    ];
    let whole = [
        &tensor.object_card_ids,
        &tensor.object_groups,
        &tensor.object_node_ids,
        &tensor.edge_source_indices,
        &tensor.edge_target_indices,
        &tensor.action_ref_card_ids,
        &tensor.action_ref_action_indices,
        &tensor.action_ref_node_indices,
    ];
    floats
        .into_iter()
        .flat_map(|column| {
            std::iter::once(column.len() as i64)
                .chain(column.iter().map(|x| i64::from(x.to_bits())))
        })
        .chain(
            whole.into_iter().flat_map(|column| {
                std::iter::once(column.len() as i64).chain(column.iter().copied())
            }),
        )
        .collect()
}

/// Plays a stored episode again, twice, from its own fields and recorded
/// choices alone: every decision has the recorded place, actor and tensor,
/// and the game ends in the recorded terminal and in one state.
pub(crate) fn replay_stored_episode_v1(pin: &PinnedFileV1) -> ExpandedEpisodeV1 {
    let stored = super::read_trajectory_batch_v1(std::slice::from_ref(pin), 1)
        .unwrap()
        .remove(0);
    super::validate_trajectory(&stored).unwrap();
    let [first, second] = [0, 1].map(|_| {
        let mut game = start(&stored.episode);
        for row in &stored.decisions {
            let d = decision(&game);
            assert_eq!(
                (d.step, d.physical_decision_id, d.substep_index),
                (row.step, row.physical_decision_id, row.substep_index)
            );
            assert_eq!(super::seat(d.acting_player), row.actor);
            assert_eq!(d.legal_action_count as usize, row.logits.len());
            if !row.tensor.is_empty_v1() {
                assert!(
                    numbers(&tensor(&game)) == numbers(&row.tensor.tensor()),
                    "step {}",
                    row.step
                );
            }
            take(&mut game, row.selected as usize);
        }
        assert_eq!(
            game.current_response(),
            FastActorResponseV1::Terminal(stored.terminal.clone())
        );
        assert_eq!(
            game.pauper_opening_record_v1(),
            stored.opening_record.as_ref()
        );
        game.diagnostic_state_hash()
    });
    assert_eq!(first, second);
    stored.episode
}

/// What a stored episode holds of its London procedure, by seat.
#[derive(Debug, Default)]
pub(crate) struct StoredPregameV1 {
    /// Every pregame decision, Serum Powder offers among them.
    pub(crate) decisions: [u64; 2],
    pub(crate) offers: [u64; 2],
    pub(crate) used: [u32; 2],
}

/// The first seed from `from` on that deals `episode`'s learner a Serum
/// Powder.
pub(crate) fn seed_with_powder_v1(episode: &ExpandedEpisodeV1, from: u64) -> u64 {
    (from..from + 500)
        .find(|&seed| {
            let mut spec = episode.clone();
            spec.seed = seed;
            let game = start(&spec);
            let state = game.game_state();
            state.players[usize::from(spec.learner_seat)]
                .hand
                .iter()
                .any(|&card| state.objects.get(card).card_def == id(POWDER))
        })
        .expect("a hand with Serum Powder")
}

/// Counts a stored episode's pregame decisions along its game. Every stored
/// Serum Powder offer is a decision with two rows and no pregame mark, and
/// the episode's opening record has the same counts.
pub(crate) fn stored_pregame_v1(pin: &PinnedFileV1) -> StoredPregameV1 {
    use super::london_keep_offset_v1::PREGAME_STATE_COLUMN_V1;
    let stored = super::read_trajectory_batch_v1(std::slice::from_ref(pin), 1)
        .unwrap()
        .remove(0);
    let mut game = start(&stored.episode);
    let mut found = StoredPregameV1::default();
    for row in &stored.decisions {
        if !game.pauper_london_pending_v1() {
            break;
        }
        let seat = usize::from(row.actor);
        let offer = game.powder_offer_pending_v1();
        found.decisions[seat] += 1;
        if offer {
            assert_eq!(row.logits.len(), 2);
            found.offers[seat] += 1;
            found.used[seat] += row.selected;
        }
        // The learner's rows are the ones an update reads.
        if row.actor == stored.episode.learner_seat {
            let mark = f32::from(u8::from(!offer)).to_bits();
            assert_eq!(row.tensor.state[PREGAME_STATE_COLUMN_V1], mark);
        }
        take(&mut game, row.selected as usize);
    }
    let record = stored.opening_record.unwrap();
    assert_eq!(record.serum_powders_used, Some(found.used));
    assert_eq!(
        record
            .seats
            .each_ref()
            .map(|seat| u64::from(seat.exposed_pregame_decisions)),
        found.decisions
    );
    found
}

/// The rows of `name` in `group`.
pub(crate) fn rows(tensor: &NativeFlatDecisionTensorV2, group: Group, name: &str) -> usize {
    let token = i64::from(id(name)) + 1;
    tensor
        .object_card_ids
        .iter()
        .zip(&tensor.object_groups)
        .filter(|&(&card, &row)| card == token && row == i64::from(group as u8))
        .count()
}

fn exiled(game: &FastActorSessionV1) -> Vec<(u16, PlayerId)> {
    let state = game.game_state();
    state
        .exile
        .iter()
        .map(|&object| {
            let object = state.objects.get(object);
            assert_eq!(object.zone, Zone::Exile);
            (object.card_def, object.owner)
        })
        .collect()
}

/// `game`'s first main phase of `actor`, both hands kept, for a test that
/// changes the state before the session looks at it.
pub(crate) fn main_state(game: &FastActorSessionV1, actor: PlayerId) -> crate::state::GameState {
    let mut state = game.game_state().clone();
    state.step = Step::Main1;
    state.active_player = actor;
    state.priority_player = actor;
    state
}

#[test]
fn vintage_start_value_round_trips_and_changes_no_london_byte() {
    let deck = |label: &str| ExpandedDeckListV1 {
        label: label.into(),
        mainboard: vec![1, 2],
        sideboard: vec![3],
    };
    let london = episode([deck("a"), deck("b")], true, None);
    let decks = r#"[{"label":"a","mainboard":[1,2],"sideboard":[3]},{"label":"b","mainboard":[1,2],"sideboard":[3]}]"#;
    // The London episode's bytes from before the Vintage value existed.
    let expected = format!(
        concat!(
            r#"{{"id":"deck-format","seed":4210752,"starting_player":1,"learner_seat":0,"#,
            r#""registered":{0},"selected":{0},"postboard":false,"#,
            r#""max_physical_decisions":100000,"max_policy_steps":1000000,"#,
            r#""opening":"london-v1","mulligan_modes":["learned","learned"]}}"#
        ),
        decks
    );
    assert_eq!(serde_json::to_string(&london).unwrap(), expected);
    assert_eq!(
        serde_json::from_str::<ExpandedEpisodeV1>(&expected).unwrap(),
        london
    );

    let mut vintage = london.clone();
    vintage.opening = Some(PauperOpeningV1::VintageLondonV1);
    let text = serde_json::to_string(&vintage).unwrap();
    assert_eq!(text, expected.replace("london-v1", "vintage-london-v1"));
    let read: ExpandedEpisodeV1 = serde_json::from_str(&text).unwrap();
    assert_eq!(read, vintage);
    assert_ne!(read, london);
    for unknown in ["vintage-v1", "vintage-london-v2", "VintageLondonV1"] {
        let text = expected.replace("london-v1", unknown);
        assert!(
            serde_json::from_str::<ExpandedEpisodeV1>(&text).is_err(),
            "{unknown}"
        );
    }
}

#[test]
fn vintage_start_is_refused_without_the_fields_it_needs() {
    let good = vintage([lurrus_deck(), plains_deck()]);
    good.configurations().unwrap();
    good.check_scheduled_vintage_v1().unwrap();
    type Change = fn(&mut ExpandedEpisodeV1);
    let changes: [(Change, &str); 7] = [
        (
            |e| {
                e.cube_flat_action_contract = false;
                e.hand_knowledge_by_name_v2 = false;
            },
            "vintage-london-v1 requires cube_flat_action_contract",
        ),
        (
            |e| e.flat_v9 = false,
            "vintage-london-v1 requires cube_flat_action_contract, flat_v9",
        ),
        (
            |e| e.priority_windows = None,
            "vintage-london-v1 requires cube_flat_action_contract, flat_v9",
        ),
        (
            |e| e.priority_windows = Some([ActionWindowsV1; 2]),
            "vintage-london-v1 requires cube_flat_action_contract, flat_v9",
        ),
        (|e| e.mulligan_modes = None, ""),
        (
            |e| e.mulligan_modes = Some([PauperMulliganModeV1::KeepSeven; 2]),
            "the learner seat's mulligans are learned",
        ),
        (|e| e.deck_format = None, ""),
    ];
    for (index, (change, expected)) in changes.into_iter().enumerate() {
        let mut bad = good.clone();
        change(&mut bad);
        let error = bad.configurations().unwrap_err();
        assert!(error.contains(expected), "{index}: {error}");
        assert_eq!(bad.check_scheduled_vintage_v1().unwrap_err(), error);
        // The builder refuses as well, with the good episode's lists.
        assert!(episode_session_v1(&bad, &good.configurations().unwrap()).is_err());
    }
    // Hand knowledge by name is the caller's choice.
    let mut by_object = good.clone();
    by_object.hand_knowledge_by_name_v2 = false;
    assert!(!start(&by_object).game_state().hand_knowledge_by_name_v2);
    assert!(start(&good).game_state().hand_knowledge_by_name_v2);
}

/// A game state without the two things that every Vintage game adds: the
/// public outside-game profile, and the history's mark for the ages of
/// phased-out permanents.
fn without_vintage_marks(mut state: serde_json::Value) -> serde_json::Value {
    let fields = state.as_object_mut().unwrap();
    if let Some(eternal) = fields.get_mut("eternal_v1") {
        eternal.as_object_mut().unwrap().remove("outside_game");
        if *eternal == serde_json::json!({ "energy": [0, 0] }) {
            fields.remove("eternal_v1");
        }
    }
    if let Some(history) = fields.get_mut("flat_v9_history_v1") {
        history.as_object_mut().unwrap().remove("phased_out");
    }
    state
}

/// Without a companion and with empty sideboards the new opening is the
/// London v1 game, decision by decision and number by number.
#[test]
fn vintage_start_with_nothing_to_add_plays_the_london_game() {
    let lists = [
        list(
            "black",
            &[("Swamp", 40), ("Mox Jet", 4), ("Thoughtseize", 4)],
            &[],
        ),
        list(
            "white",
            &[
                ("Plains", 40),
                ("Mox Pearl", 4),
                ("Swords to Plowshares", 4),
            ],
            &[],
        ),
    ];
    for seed in [3_u64, 77, 1_001] {
        let mut spec = vintage(lists.clone());
        spec.seed = seed;
        spec.starting_player = u8::try_from(seed % 2).unwrap();
        let mut before = spec.clone();
        before.opening = Some(PauperOpeningV1::LondonV1);
        let mut games = [start(&before), start(&spec)];
        assert_eq!(
            games.each_ref().map(FastActorSessionV1::vintage_session_v1),
            [false, true]
        );
        let mut picks = SplitMix64::seed(seed);
        for step in 0..160 {
            let [london, vintage] = &games;
            assert_eq!(london.current_response(), vintage.current_response());
            assert_eq!(london.max_stack_objects(), vintage.max_stack_objects());
            let states = [london, vintage].map(|game| {
                without_vintage_marks(serde_json::to_value(game.game_state()).unwrap())
            });
            assert!(states[0] == states[1], "seed {seed}, step {step}");
            let FastActorResponseV1::Decision(d) = london.current_response() else {
                break;
            };
            assert_eq!(menu(london), menu(vintage));
            assert_eq!(numbers(&tensor(london)), numbers(&tensor(vintage)));
            let pick = (picks.next_u64() % u64::from(d.legal_action_count)) as usize;
            for game in &mut games {
                take(game, pick);
            }
        }
        let [london, vintage] = games.map(|game| game.pauper_opening_record_v1().cloned());
        let (london, vintage) = (london.unwrap(), vintage.unwrap());
        assert_eq!(london.opening, PauperOpeningV1::LondonV1);
        assert_eq!(vintage.opening, PauperOpeningV1::VintageLondonV1);
        assert_eq!(london.seats, vintage.seats);
        assert_eq!(london.serum_powders_used, None);
        assert_eq!(vintage.serum_powders_used, Some([0; 2]));
    }
}

#[test]
fn vintage_start_puts_lurrus_in_exile_and_fourteen_cards_outside() {
    for seat in SEATS {
        let mut lists = [plains_deck(), plains_deck()];
        lists[seat.index()] = lurrus_deck();
        let spec = vintage(lists.clone());
        let mut game = start(&spec);
        assert!(game.pauper_london_pending_v1());
        assert_eq!(exiled(&game), [(id(LURRUS), seat)]);
        for player in SEATS {
            assert_eq!(
                outside_the_game(game.game_state(), player),
                cards(FOURTEEN),
                "{player:?}"
            );
        }
        // The deal is the deal of the same main decks under London v1.
        let mut london = spec.clone();
        london.opening = Some(PauperOpeningV1::LondonV1);
        let london = start(&london);
        let dealt = |game: &FastActorSessionV1| {
            game.game_state().players.each_ref().map(|player| {
                [&player.hand, &player.library].map(|zone| {
                    zone.iter()
                        .map(|&card| game.game_state().objects.get(card).card_def)
                        .collect::<Vec<_>>()
                })
            })
        };
        assert_eq!(dealt(&game), dealt(&london));
        assert!(exiled(&london).is_empty());
        // Each player's first decision shows the companion, face up.
        for _ in 0..2 {
            assert_eq!(rows(&tensor(&game), Group::Exile, LURRUS), 1);
            for name in ["Dismember", "Mindbreak Trap", "Portable Hole"] {
                let token = i64::from(id(name)) + 1;
                assert!(!tensor(&game).object_card_ids.contains(&token), "{name}");
            }
            choose(&mut game, keep);
        }
        assert_eq!(rows(&tensor(&game), Group::Exile, LURRUS), 1);
        assert_eq!(
            game.pauper_opening_record_v1().unwrap().opening,
            PauperOpeningV1::VintageLondonV1
        );
        // A snapshot keeps the kind of session and both additions.
        let snapshot = game.snapshot_v1();
        let mut restored = start(&vintage([plains_deck(), plains_deck()]));
        restored.restore_v1(&snapshot);
        assert!(restored.vintage_session_v1());
        assert_eq!(numbers(&tensor(&restored)), numbers(&tensor(&game)));
        assert_eq!(exiled(&restored), exiled(&game));
    }
}

/// The companion is derived from the selected lists: the deck's condition
/// decides, 61 cards are fine, and a second copy stays outside the game.
#[test]
fn vintage_start_derives_the_companion_from_the_lists() {
    let side = {
        let mut side = FOURTEEN.to_vec();
        side.push((LURRUS, 1));
        side
    };
    // One artifact with mana value four breaks the condition.
    let broken = list("broken", &[("Swamp", 59), ("The One Ring", 1)], &side);
    let game = start(&vintage([broken, plains_deck()]));
    assert!(exiled(&game).is_empty());
    assert_eq!(
        outside_the_game(game.game_state(), PlayerId::P0),
        cards(&side)
    );

    let sixty_one = list("sixty-one", &[("Swamp", 57), ("Mox Jet", 4)], &side);
    let game = start(&vintage([sixty_one, plains_deck()]));
    assert_eq!(exiled(&game), [(id(LURRUS), PlayerId::P0)]);
    let state = game.game_state();
    assert_eq!(state.players[0].library.len(), 54);
    assert_eq!(state.players[1].library.len(), 53);

    let two = list("two", &[("Swamp", 60)], &[(LURRUS, 2), ("Dismember", 3)]);
    let game = start(&vintage([two, plains_deck()]));
    assert_eq!(exiled(&game), [(id(LURRUS), PlayerId::P0)]);
    assert_eq!(
        outside_the_game(game.game_state(), PlayerId::P0),
        cards(&[(LURRUS, 1), ("Dismember", 3)])
    );

    // A postboard game derives it from the lists of that game: with a card
    // that breaks the condition moved in, Lurrus is an ordinary card.
    let registered = list(
        "postboard",
        &[("Swamp", 60)],
        &[(LURRUS, 1), ("The One Ring", 1)],
    );
    let selected = list(
        "postboard",
        &[("Swamp", 59), ("The One Ring", 1)],
        &[(LURRUS, 1), ("Swamp", 1)],
    );
    let mut spec = vintage([registered, plains_deck()]);
    assert_eq!(exiled(&start(&spec)), [(id(LURRUS), PlayerId::P0)]);
    spec.selected[0] = selected;
    spec.postboard = true;
    let game = start(&spec);
    assert!(exiled(&game).is_empty());
    assert_eq!(
        outside_the_game(game.game_state(), PlayerId::P0),
        cards(&[(LURRUS, 1), ("Swamp", 1)])
    );
}

#[test]
fn vintage_start_refuses_two_companions_before_any_game() {
    let both = list(
        "both",
        &[("Swamp", 60)],
        &[(LURRUS, 1), ("Lutri, the Spellchaser", 1), ("Dismember", 2)],
    );
    for seat in 0..2 {
        let mut lists = [plains_deck(), plains_deck()];
        lists[seat] = both.clone();
        let spec = vintage(lists);
        let error = spec.configurations().unwrap_err();
        assert!(
            error.contains(&format!("seat {seat}"))
                && error.contains(LURRUS)
                && error.contains("Lutri, the Spellchaser"),
            "{error}"
        );
        assert_eq!(spec.check_scheduled_vintage_v1().unwrap_err(), error);
        // The same lists stay an ordinary London episode.
        let mut london = spec.clone();
        london.opening = Some(PauperOpeningV1::LondonV1);
        london.configurations().unwrap();
        london.check_scheduled_vintage_v1().unwrap();
    }
    // One of the two is out when the deck breaks its condition.
    let one = list(
        "one",
        &[("Swamp", 56), ("Mox Jet", 4)],
        &[(LURRUS, 1), ("Lutri, the Spellchaser", 1)],
    );
    let game = start(&vintage([one, plains_deck()]));
    assert_eq!(exiled(&game), [(id(LURRUS), PlayerId::P0)]);
}

/// The special action in a real game: not payable with fewer than three
/// lands, then offered in the main phase, encoded, paid, and the card is
/// cast from the hand on a later turn.
#[test]
fn vintage_start_companion_goes_to_the_hand_for_three_mana() {
    for owner in SEATS {
        let mut lists = [plains_deck(), plains_deck()];
        lists[owner.index()] = list("lurrus", &[("Swamp", 60)], &[(LURRUS, 1)]);
        let mut game = start(&vintage(lists));
        keep_both(&mut game);
        let offer = |row: &Action| {
            matches!(row, Action::ActivateAbility { source, ability_index: 0, .. }
                if source.card_db_id == id(LURRUS))
        };
        let lands =
            |game: &FastActorSessionV1| game.game_state().players[owner.index()].battlefield.len();
        play_until(&mut game, |game| at_main_of(game, owner));
        assert_eq!(lands(&game), 0);
        assert_eq!(position(&game, offer), None);
        play_until(&mut game, |game| {
            at_main_of(game, owner) && lands(game) == 3
        });
        let before = tensor(&game);
        assert_eq!(rows(&before, Group::Exile, LURRUS), 1);
        assert_eq!(rows(&before, Group::SelfHand, LURRUS), 0);
        choose(&mut game, offer);
        let state = game.game_state();
        assert!(state.exile.is_empty());
        assert!(state.stack.is_empty());
        let companion = *state.players[owner.index()]
            .hand
            .iter()
            .find(|&&card| state.objects.get(card).card_def == id(LURRUS))
            .expect("the companion is in its owner's hand");
        assert!(state.players[owner.index()]
            .battlefield
            .iter()
            .all(|&land| state.objects.get(land).tapped));
        assert!(state
            .known_hand_cards(owner.opponent(), owner)
            .iter()
            .any(|known| known.object == companion));
        assert_eq!(decision(&game).acting_player, owner.into());
        let after = tensor(&game);
        assert_eq!(rows(&after, Group::Exile, LURRUS), 0);
        assert_eq!(rows(&after, Group::SelfHand, LURRUS), 1);
        assert_eq!(position(&game, offer), None);

        let cast = |row: &Action| {
            matches!(row, Action::CastSpell { source, .. }
                if source.arena_id == companion.0)
        };
        play_until(&mut game, |game| {
            at_main_of(game, owner) && position(game, cast).is_some()
        });
        choose(&mut game, cast);
        play_until(&mut game, |game| {
            game.game_state().objects.get(companion).zone == Zone::Battlefield
        });
        tensor(&game);
    }
}

/// Karn, the Great Creator's -2 finds an artifact of the sideboard. While
/// the choice is open, and after it is declined, the opponent's view is the
/// same for two sideboards with different artifacts.
#[test]
fn vintage_start_karn_finds_a_sideboard_artifact_and_shows_no_hidden_card() {
    const KARN: &str = "Karn, the Great Creator";
    let sideboards: [&[(&str, usize)]; 2] = [
        &[("Mycosynth Lattice", 1), ("Dismember", 3)],
        &[
            ("Portable Hole", 1),
            ("Pithing Needle", 2),
            ("Grafdigger's Cage", 1),
        ],
    ];
    for actor in SEATS {
        let opened = sideboards.map(|side| {
            let mut lists = [plains_deck(), plains_deck()];
            lists[actor.index()] = list("karn", &[("Swamp", 60)], side);
            let mut spec = vintage(lists);
            spec.starting_player = u8::try_from(actor.index()).unwrap();
            let mut game = start(&spec);
            keep_both(&mut game);
            let mut state = main_state(&game, actor);
            let karn = put(&mut state, actor, KARN, Zone::Battlefield);
            crate::planeswalker_v1::after_zone_change(&mut state, karn, None);
            let mut game = game.vintage_with_state_for_test_v1(state);
            let quiet = game.observation_for_test_v1(actor.opponent());
            let wish = menu(&game)
                .iter()
                .rposition(|row| {
                    matches!(row, Action::ActivateAbility { source, .. }
                        if source.arena_id == karn.0)
                })
                .expect("Karn offers a loyalty ability");
            take(&mut game, wish);
            play_until(&mut game, |game| {
                menu(game)
                    .iter()
                    .any(|row| matches!(row, Action::ChooseEffectOption { .. }))
            });
            assert_eq!(decision(&game).acting_player, actor.into());
            let kinds = side
                .iter()
                .filter(|(name, _)| !matches!(*name, "Dismember"))
                .count();
            assert_eq!(menu(&game).len(), 1 + kinds);
            tensor(&game);
            (game, karn, quiet)
        });
        let views = opened
            .each_ref()
            .map(|(game, _, _)| game.observation_for_test_v1(actor.opponent()));
        assert!(views[0] == views[1], "the open choice shows a hidden card");
        assert!(views[0] != opened[0].2, "the view follows the game");

        // Declining (the exile choice with nothing to choose) reaches the
        // opponent's next decision with the same numbers.
        let declined = opened.each_ref().map(|(game, _, _)| {
            let mut game = game.clone();
            take(&mut game, 0);
            play_until(&mut game, |game| {
                decision(game).acting_player == actor.opponent().into()
            });
            numbers(&tensor(&game))
        });
        assert!(declined[0] == declined[1]);

        // Taking the card moves it from the sideboard to the hand.
        let (mut game, _, _) = opened.into_iter().next().unwrap();
        take(&mut game, 1);
        let state = game.game_state();
        assert_eq!(
            outside_the_game(state, actor),
            cards(&[("Dismember", 3)]),
            "{actor:?}"
        );
        let hand = &state.players[actor.index()].hand;
        let found: Vec<ObjectId> = hand
            .iter()
            .copied()
            .filter(|&card| state.objects.get(card).card_def == id("Mycosynth Lattice"))
            .collect();
        assert_eq!(found.len(), 1);
        assert!(state
            .known_hand_cards(actor.opponent(), actor)
            .iter()
            .any(|known| known.object == found[0]));
        tensor(&game);
    }
}

/// One learner decision whose first tensor has the pregame mark, or not.
fn marked(pregame: bool) -> NativeFlatDecisionTensorV2 {
    let mut state = vec![0.0; 219];
    state[super::london_keep_offset_v1::PREGAME_STATE_COLUMN_V1] = f32::from(u8::from(pregame));
    NativeFlatDecisionTensorV2 {
        state,
        ..NativeFlatDecisionTensorV2::default()
    }
}

/// The terminal pregame advantage counts a Serum Powder decision, which has
/// no pregame mark, when its episode's mulligan choice follows it: it gets
/// `(R - V, R)`. In-game rows keep the default mode's bits, and an update of
/// another opening keeps refusing the same marks.
#[test]
fn vintage_start_terminal_advantage_counts_a_powder_decision_as_pregame() {
    use super::{
        compute_gae_targets_v1, compute_gae_targets_with_pregame_v1, gae_pairs_of_values_v1,
        vintage_start_v1::terminal_pregame_targets_v1, NativePolicyForwardInputV1,
        NativePolicyPhysicalDecisionV1, NativePolicySubstepV1, PregameAdvantageV1,
    };
    // Episode 0: Powder, announcement, Powder, Powder, announcement, play.
    // Episode 1: announcement, play. Episode 2: play only.
    let marks = [
        false, true, false, false, true, false, false, //
        true, false, false, //
        false, false,
    ];
    let pregame = [
        true, true, true, true, true, false, false, //
        true, false, false, //
        false, false,
    ];
    let ordinals = [0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 2, 2];
    let returns = [1, 1, 1, 1, 1, 1, 1, -1, -1, -1, 1, 1];
    let values = [
        -0.3125_f32,
        0.25,
        -0.1875,
        0.5,
        0.0625,
        -0.125,
        0.375, //
        0.4375,
        -0.25,
        0.125, //
        -0.0625,
        0.3125,
    ];
    let tensors = marks.map(marked);
    let substeps: Vec<Vec<NativePolicySubstepV1<'_>>> = tensors
        .iter()
        .zip(values)
        .map(|(tensor, value)| {
            vec![NativePolicySubstepV1 {
                forward: NativePolicyForwardInputV1::Encoded(Box::new(
                    super::encoded_decision_view_generic_v1(
                        tensor,
                        crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V4,
                    ),
                )),
                selected_action_index: 0,
                expected_raw_action_logit_bits: &[],
                expected_value_bits: value.to_bits(),
            }]
        })
        .collect();
    let groups: Vec<NativePolicyPhysicalDecisionV1<'_>> = substeps
        .iter()
        .zip(returns)
        .map(
            |(substeps, terminal_return)| NativePolicyPhysicalDecisionV1 {
                substeps,
                terminal_return,
                baseline_bits: 0,
            },
        )
        .collect();
    let default = compute_gae_targets_v1(&groups, &ordinals, 1.0, 0.9).unwrap();
    let terminal = terminal_pregame_targets_v1(&groups, &ordinals, 1.0, 0.9).unwrap();
    // The default series' mean and deviation normalize every row.
    let raw: Vec<f32> = gae_pairs_of_values_v1(&values, &returns, &ordinals, 1.0, 0.9)
        .unwrap()
        .into_iter()
        .map(|(advantage, _)| advantage)
        .collect();
    let count = raw.len() as f32;
    let mean = raw.iter().fold(0.0_f32, |sum, x| sum + x) / count;
    let variance = raw
        .iter()
        .fold(0.0_f32, |sum, x| sum + (x - mean) * (x - mean))
        / count;
    let denominator = variance.sqrt() + 1.0e-6;
    for index in 0..values.len() {
        let row = [
            terminal.advantages[index].to_bits(),
            terminal.value_targets[index].to_bits(),
        ];
        if pregame[index] {
            let result = f32::from(returns[index]);
            let advantage = ((result - values[index]) - mean) / denominator;
            assert_eq!(row, [advantage.to_bits(), result.to_bits()], "row {index}");
        } else {
            let ordinary = [
                default.advantages[index].to_bits(),
                default.value_targets[index].to_bits(),
            ];
            assert_eq!(row, ordinary, "row {index}");
        }
    }
    assert_eq!(terminal.pregame.as_ref().unwrap().pregame_groups, 6);
    // An update of another opening refuses these marks as before.
    let error = compute_gae_targets_with_pregame_v1(
        &groups,
        &ordinals,
        1.0,
        0.9,
        PregameAdvantageV1::TerminalV1,
    )
    .err()
    .unwrap();
    assert!(
        error.contains("a pregame decision follows an in-game decision"),
        "{error}"
    );
    assert!(terminal_pregame_targets_v1(&groups, &ordinals, 0.99, 0.9).is_err());
}

/// One forgotten line in a batch is refused, in either order.
#[test]
fn vintage_start_batches_are_all_vintage_or_not_at_all() {
    use super::cube_hand_v2::check_batch;
    use super::vintage_start_v1::check_unmixed_v1;
    let vintage = vintage([lurrus_deck(), plains_deck()]);
    let mut london = vintage.clone();
    london.opening = Some(PauperOpeningV1::LondonV1);
    let mut none = vintage.clone();
    none.opening = None;
    none.mulligan_modes = None;
    none.priority_windows = None;
    check_batch([&vintage, &vintage]).unwrap();
    check_batch([&london, &none, &london]).unwrap();
    for other in [&london, &none] {
        for mixed in [[&vintage, other], [other, &vintage]] {
            for error in [
                check_batch(mixed).unwrap_err(),
                check_unmixed_v1(mixed).unwrap_err(),
            ] {
                assert!(error.contains("every episode"), "{error}");
            }
        }
    }
}

/// Chancellor of the Annex is asked for in the game's first upkeep. The
/// engine's own rule does that without a Vintage opening; this pins it.
#[test]
fn vintage_start_asks_for_the_chancellor_in_the_first_upkeep() {
    const CHANCELLOR: &str = "Chancellor of the Annex";
    for owner in SEATS {
        let mut lists = [plains_deck(), plains_deck()];
        lists[owner.index()] = list(
            "chancellor",
            &[("Plains", 40), (CHANCELLOR, 4), ("Mox Pearl", 4)],
            &[],
        );
        let mut spec = vintage(lists);
        let holds = |game: &FastActorSessionV1| {
            let state = game.game_state();
            state.players[owner.index()]
                .hand
                .iter()
                .filter(|&&card| state.objects.get(card).card_def == id(CHANCELLOR))
                .count()
                == 1
        };
        spec.seed = (0..500)
            .find(|&seed| {
                let mut spec = spec.clone();
                spec.seed = seed;
                holds(&start(&spec))
            })
            .expect("a hand with one Chancellor");
        let mut game = start(&spec);
        keep_both(&mut game);
        play_until(&mut game, |game| {
            menu(game)
                .iter()
                .any(|row| matches!(row, Action::ChooseEffectOption { .. }))
        });
        let state = game.game_state();
        assert_eq!((state.turn, state.step), (1, Step::Upkeep));
        assert_eq!(decision(&game).acting_player, owner.into());
        assert!(menu(&game).iter().all(|row| {
            matches!(row, Action::ChooseEffectOption { source, option_count: 2, .. }
                if source.card_db_id == id(CHANCELLOR))
        }));
        assert_eq!(rows(&tensor(&game), Group::SelfHand, CHANCELLOR), 1);
        let [revealed, declined] = [0, 1].map(|option| {
            let mut game = game.clone();
            take(&mut game, option);
            tensor(&game);
            game.game_state()
                .known_hand_cards(owner.opponent(), owner)
                .len()
        });
        assert_eq!((revealed, declined), (1, 0));
    }
}

const POWDER: &str = "Serum Powder";

fn powder_row(row: &Action) -> bool {
    matches!(row, Action::ChooseEffectOption { source, option_count: 2, .. }
        if source.card_db_id == id(POWDER))
}

/// Sixty Serum Powders for `owner`, so that every hand has one, against
/// Plains. Player zero starts.
fn powder_game(owner: PlayerId) -> ExpandedEpisodeV1 {
    let mut lists = [plains_deck(), plains_deck()];
    lists[owner.index()] = list("powder", &[(POWDER, 60)], &[]);
    vintage(lists)
}

/// Goes to `owner`'s first Powder offer: player zero, who starts, keeps
/// first when the Powders are player one's.
fn to_first_offer(game: &mut FastActorSessionV1, owner: PlayerId) {
    if owner == PlayerId::P1 {
        choose(game, keep);
    }
    assert!(game.powder_offer_pending_v1());
}

/// The pending decision is `owner`'s Powder offer: two ordinary option rows
/// without the pregame mark, which the keep offset leaves alone.
fn assert_offer(game: &FastActorSessionV1, owner: PlayerId) -> NativeFlatDecisionTensorV2 {
    use super::london_keep_offset_v1::{offset_logits_v1, OffsetVectorV1, PREGAME_STATE_COLUMN_V1};
    assert_eq!(decision(game).acting_player, owner.into());
    assert!(game.pauper_london_pending_v1() && game.powder_offer_pending_v1());
    assert!(!game.london_rows_pending_v1());
    let rows = menu(game);
    assert!(rows.len() == 2 && rows.iter().all(powder_row), "{rows:?}");
    let tensor = tensor(game);
    assert_eq!(tensor.state[PREGAME_STATE_COLUMN_V1], 0.0);
    let offset = OffsetVectorV1::scalar(50.0);
    let logits = [0.5, -0.25];
    assert_eq!(
        offset_logits_v1(&logits, &tensor.state, &tensor.action_features, &offset).unwrap(),
        None
    );
    tensor
}

/// Serum Powder is offered before the mulligan choice, again for every new
/// hand, also after a mulligan. Taking it exiles the hand, face up, and
/// draws as many cards. The opening record counts mulligans as before.
#[test]
fn vintage_start_powder_is_offered_for_every_new_hand() {
    use super::london_keep_offset_v1::PREGAME_STATE_COLUMN_V1;
    let london = |row: &Action| matches!(row, Action::ChooseLondonMulligan { .. });
    for owner in SEATS {
        let mut game = start_unregistered(&powder_game(owner));
        to_first_offer(&mut game, owner);
        // Hand, library, exile.
        let sizes = |game: &FastActorSessionV1| {
            let player = &game.game_state().players[owner.index()];
            [player.hand.len(), player.library.len(), exiled(game).len()]
        };
        let offer = assert_offer(&game, owner);
        assert_eq!(sizes(&game), [7, 53, 0]);
        assert_eq!(rows(&offer, Group::SelfHand, POWDER), 7);
        take(&mut game, 1);
        let offer = assert_offer(&game, owner);
        assert_eq!(sizes(&game), [7, 46, 7]);
        assert_eq!(rows(&offer, Group::Exile, POWDER), 7);

        // Declined: the same hand's mulligan choice follows, with its mark.
        take(&mut game, 0);
        assert!(!game.powder_offer_pending_v1() && game.london_rows_pending_v1());
        assert!(menu(&game).iter().all(london), "{:?}", menu(&game));
        assert_eq!(tensor(&game).state[PREGAME_STATE_COLUMN_V1], 1.0);
        choose(&mut game, |row| london(row) && !keep(row));
        if owner == PlayerId::P0 {
            choose(&mut game, keep);
        }
        // The mulligan's card goes to the bottom, then the six cards left
        // are offered.
        assert_eq!(sizes(&game), [7, 46, 7]);
        assert!(menu(&game)
            .iter()
            .all(|row| matches!(row, Action::ChooseLondonBottom { .. })));
        take(&mut game, 0);
        assert_offer(&game, owner);
        assert_eq!(sizes(&game), [6, 47, 7]);
        take(&mut game, 1);
        assert_offer(&game, owner);
        assert_eq!(sizes(&game), [6, 41, 13]);
        take(&mut game, 0);
        choose(&mut game, keep);

        assert!(!game.pauper_london_pending_v1() && !game.powder_offer_pending_v1());
        let record = game.pauper_opening_record_v1().unwrap();
        let seat = &record.seats[owner.index()];
        assert_eq!((seat.mulligans_taken, seat.kept_hand_size), (1, 6));
        // Four offers, two mulligan choices and one card for the bottom.
        assert_eq!(seat.exposed_pregame_decisions, 7);
        let mut used = [0; 2];
        used[owner.index()] = 2;
        assert_eq!(record.serum_powders_used, Some(used));
        let other = &record.seats[owner.opponent().index()];
        assert_eq!((other.mulligans_taken, other.kept_hand_size), (0, 7));
        assert_eq!(other.exposed_pregame_decisions, 1);
        let first = decision(&game);
        assert_eq!((first.step, first.physical_decision_id), (8, 8));
        assert_eq!(rows(&tensor(&game), Group::Exile, POWDER), 13);
        play_until(&mut game, |game| {
            tensor(game);
            game.game_state().turn == 4
        });
    }
}

/// The count of used Serum Powders is in every Vintage record and in no
/// other, and it fits the decisions the seat made.
#[test]
fn vintage_start_records_count_used_powders() {
    let episode = powder_game(PlayerId::P0);
    let mut game = start_unregistered(&episode);
    for row in [1, 1, 0] {
        take(&mut game, row);
    }
    keep_both(&mut game);
    let record = game.pauper_opening_record_v1().unwrap().clone();
    assert_eq!(record.serum_powders_used, Some([2, 0]));
    let text = serde_json::to_string(&record).unwrap();
    assert!(text.ends_with(r#""serum_powders_used":[2,0]}"#), "{text}");
    assert_eq!(
        serde_json::from_str::<super::PauperOpeningRecordV1>(&text).unwrap(),
        record
    );
    let check = |episode: &ExpandedEpisodeV1, record: &super::PauperOpeningRecordV1| {
        super::validate_opening_record_v1(episode, Some(record))
    };
    check(&episode, &record).unwrap();
    for wrong in [None, Some([4, 0]), Some([0, 1])] {
        let mut record = record.clone();
        record.serum_powders_used = wrong;
        assert!(check(&episode, &record).is_err(), "{wrong:?}");
    }
    let mut london = episode.clone();
    london.opening = Some(PauperOpeningV1::LondonV1);
    let mut of_london = record.clone();
    of_london.opening = PauperOpeningV1::LondonV1;
    assert!(check(&london, &of_london).is_err());
    of_london.serum_powders_used = None;
    check(&london, &of_london).unwrap();
    let text = serde_json::to_string(&of_london).unwrap();
    assert!(!text.contains("serum_powders"), "{text}");
}

/// A declined offer shows the other player nothing: its next decision has
/// the same numbers as against a deck of Swamps.
#[test]
fn vintage_start_a_declined_powder_stays_hidden() {
    let mut powder = start_unregistered(&powder_game(PlayerId::P0));
    let swamps = list("swamps", &[("Swamp", 60)], &[]);
    let mut swamp = start(&vintage([swamps, plains_deck()]));
    take(&mut powder, 0);
    for game in [&mut powder, &mut swamp] {
        choose(game, keep);
        assert_eq!(decision(game).acting_player, PlayerId::P1.into());
    }
    assert!(numbers(&tensor(&powder)) == numbers(&tensor(&swamp)));
}

/// A keep-seven seat declines Serum Powder without a decision, a counter or
/// a random draw: the game is the one of a seat without Powder.
#[test]
fn vintage_start_a_keep_seven_seat_declines_powder_silently() {
    for starting_player in 0..2 {
        let [mut powder, mut swamp] = [POWDER, "Swamp"].map(|name| {
            let mut spec = vintage([plains_deck(), list("opponent", &[(name, 60)], &[])]);
            spec.starting_player = starting_player;
            spec.mulligan_modes = Some([
                PauperMulliganModeV1::Learned,
                PauperMulliganModeV1::KeepSeven,
            ]);
            start_unregistered(&spec)
        });
        let same = |powder: &FastActorSessionV1, swamp: &FastActorSessionV1| {
            assert_eq!(powder.current_response(), swamp.current_response());
            let [powder, swamp] = [powder, swamp].map(|game| {
                serde_json::to_value(game.game_state()).unwrap()["environment_randomization_v2"]
                    .clone()
            });
            assert!(!powder.is_null() && powder == swamp);
        };
        same(&powder, &swamp);
        assert_eq!(decision(&powder).acting_player, PlayerId::P0.into());
        assert!(numbers(&tensor(&powder)) == numbers(&tensor(&swamp)));
        for game in [&mut powder, &mut swamp] {
            choose(game, keep);
            assert!(!game.pauper_london_pending_v1());
            assert!(exiled(game).is_empty());
        }
        same(&powder, &swamp);
        let record = powder.pauper_opening_record_v1();
        assert_eq!(record, swamp.pauper_opening_record_v1());
        let seat = &record.unwrap().seats[1];
        assert_eq!((seat.mulligans_taken, seat.kept_hand_size), (0, 7));
        assert_eq!(seat.exposed_pregame_decisions, 0);
        assert_eq!(record.unwrap().serum_powders_used, Some([0; 2]));
    }
}

/// A snapshot taken at a Powder offer goes on as the same game, also in a
/// session that was started from other lists.
#[test]
fn vintage_start_a_powder_game_restores_in_the_middle() {
    for seed in 0..4 {
        let mut game = start_unregistered(&powder_game(PlayerId::P0));
        take(&mut game, 1);
        assert_offer(&game, PlayerId::P0);
        let snapshot = game.snapshot_v1();
        let play = |game: &mut FastActorSessionV1| {
            let mut picks = SplitMix64::seed(seed);
            let mut seen = Vec::new();
            for _ in 0..60 {
                let FastActorResponseV1::Decision(d) = game.current_response() else {
                    break;
                };
                seen.push((d, numbers(&tensor(game))));
                take(
                    game,
                    (picks.next_u64() % u64::from(d.legal_action_count)) as usize,
                );
            }
            (
                seen,
                game.diagnostic_state_hash(),
                game.pauper_opening_record_v1().cloned(),
            )
        };
        let first = play(&mut game);
        assert!(first.0.len() > 10);
        let mut other = start(&vintage([plains_deck(), lurrus_deck()]));
        for restored in [&mut game, &mut other] {
            restored.restore_v1(&snapshot);
            assert_offer(restored, PlayerId::P0);
            assert!(play(restored) == first, "seed {seed}");
        }
    }
}

/// The exported observation of a Powder offer has no London fact: the
/// reference reads them only with the London rows, which follow.
#[test]
fn vintage_start_the_export_of_a_powder_offer_names_no_london_fact() {
    for owner in SEATS {
        let mut game = start_unregistered(&powder_game(owner));
        to_first_offer(&mut game, owner);
        let export =
            |game: &FastActorSessionV1| game.flat_v9_observation_json_v1(decision(game)).unwrap();
        let offer = export(&game);
        assert!(offer["projection"].get("london_mulligans").is_none());
        assert!(offer["extensions"].get("london_pregame").is_none());
        take(&mut game, 0);
        let choice = export(&game);
        assert!(choice["projection"]["london_mulligans"].is_object());
        assert_eq!(choice["extensions"]["london_pregame"]["phase"], "announce");
    }
}

/// Serum Powder decisions for the comparison with the Python reference
/// (`test_cube_rust_cases_match_bit_for_bit`).
pub(crate) fn parity_cases_v1(mut record: impl FnMut(&FastActorSessionV1, &str)) {
    for owner in SEATS {
        let mut game = start_unregistered(&powder_game(owner));
        to_first_offer(&mut game, owner);
        record(&game, &format!("powder-first-{}", owner.index()));
        take(&mut game, 1);
        record(&game, &format!("powder-again-{}", owner.index()));
        take(&mut game, 0);
        record(&game, &format!("powder-declined-{}", owner.index()));
    }
}
