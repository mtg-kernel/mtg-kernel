//! Echo paid with mana that deals damage to its controller (#1793): the
//! colors of a painland or a Talisman. The player is asked and chooses each
//! such tap (CR 608.2g, 605.3a). The engine never makes one by itself.

use super::*;
use mtg_kernel::infoset_v1::{export_v2, export_v3, ExportInputV1};
use mtg_kernel::rl::{enable_public_shroud_v1, policy_legal_action_candidates_v5, ObservationV5};
use serde_json::Value;

const SEATS: [PlayerId; 2] = [P0, P1];

/// When a test saves and loads the game.
#[derive(Clone, Copy, PartialEq)]
enum Reload {
    Never,
    BeforePayment,
    AtEachQuestion,
}

const RELOADS: [Reload; 3] = [Reload::Never, Reload::BeforePayment, Reload::AtEachQuestion];

/// An echo cost that one damaging tap completes: the creature, the
/// permanents that can pay, and the color the last of them has to add.
type Row = (&'static str, &'static [&'static str], ManaColor);

const PAYABLE: [Row; 7] = [
    // The two positions of the report.
    (
        "Multani's Acolyte",
        &["Forest", "Yavimaya Coast"],
        ManaColor::G,
    ),
    (
        "Ghitu Slinger",
        &["Plains", "Plains", "Battlefield Forge"],
        ManaColor::R,
    ),
    // The supported Survival list plays these two together.
    (
        "Multani's Acolyte",
        &["Forest", "Karplusan Forest"],
        ManaColor::G,
    ),
    // The supported Full English Breakfast list plays these two together.
    (
        "Karmic Guide",
        &["Forest", "Forest", "Forest", "Plains", "Brushland"],
        ManaColor::W,
    ),
    (
        "Deranged Hermit",
        &[
            "Mountain",
            "Mountain",
            "Mountain",
            "Forest",
            "Karplusan Forest",
        ],
        ManaColor::G,
    ),
    (
        "Avalanche Riders",
        &["Forest", "Forest", "Forest", "Karplusan Forest"],
        ManaColor::R,
    ),
    // A Talisman is an artifact with a painland's abilities.
    (
        "Multani's Acolyte",
        &["Forest", "Talisman of Curiosity"],
        ManaColor::G,
    ),
];

/// These ask "pay or sacrifice" first, even if nothing can pay. The others
/// are asked only if the cost is payable.
fn always_asks(creature: &str) -> bool {
    ["Avalanche Riders", "Ghitu Slinger", "Karmic Guide"].contains(&creature)
}

struct Echo {
    state: GameState,
    seat: PlayerId,
    name: &'static str,
    creature: ObjectId,
    permanents: Vec<ObjectId>,
    reload: Reload,
}

fn start(seat: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = seat;
    state.priority_player = seat;
    state
}

fn reloaded(state: &GameState) -> GameState {
    let loaded: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), loaded.state_hash());
    loaded
}

/// Adds every tap an option of a saved question names to `found`, in order.
fn collect_taps(saved: &Value, found: &mut Vec<(ObjectId, ManaColor)>) {
    match saved {
        Value::Array(items) => items.iter().for_each(|item| collect_taps(item, found)),
        Value::Object(fields) => {
            for (name, value) in fields {
                if name == "EchoTapV1" {
                    let object = serde_json::from_value(value["source"]["object"].clone());
                    let color = serde_json::from_value(value["color"].clone());
                    found.push((object.unwrap(), color.unwrap()));
                } else {
                    collect_taps(value, found);
                }
            }
        }
        _ => {}
    }
}

impl Echo {
    /// `seat`'s upkeep with the echo trigger of `name` on the stack.
    fn new(
        mut state: GameState,
        seat: PlayerId,
        name: &'static str,
        permanents: &[&str],
        prepare: impl FnOnce(&mut GameState, &[ObjectId]),
    ) -> Self {
        let creature = put(&mut state, seat, name, Zone::Hand);
        enter(&mut state, creature);
        let opponent = Target::Player(seat.opponent());
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&opponent) => {
                Action::ChooseTarget(opponent)
            }
            other => first_answer(other),
        });
        let permanents = permanents
            .iter()
            .map(|name| put(&mut state, seat, name, Zone::Battlefield))
            .collect::<Vec<_>>();
        prepare(&mut state, &permanents);
        let turn = state.turn;
        run_until(
            &mut state,
            |state| {
                state.turn > turn
                    && state.active_player == seat
                    && state.step == Step::Upkeep
                    && state.stack.iter().any(|item| item.source == creature)
            },
            |_, _| None,
        );
        assert_eq!(state.players[seat.index()].life, 20);
        Self {
            state,
            seat,
            name,
            creature,
            permanents,
            reload: Reload::Never,
        }
    }

    fn with_reload(mut self, reload: Reload) -> Self {
        self.reload = reload;
        if reload == Reload::BeforePayment {
            self.state = reloaded(&self.state);
        }
        self
    }

    /// Plays on to the next question and returns the damaging taps it offers,
    /// none for "pay or sacrifice". `None` if the trigger has resolved.
    fn question(&mut self) -> Option<Vec<(ObjectId, ManaColor)>> {
        match settle(&mut self.state)? {
            Decision::ChooseEffectOption {
                player,
                option_count,
                ..
            } => {
                assert_eq!(player, self.seat);
                let pending = self.state.engine.pending_effect.as_ref().unwrap();
                let saved = serde_json::to_value(pending).unwrap();
                let mut taps = Vec::new();
                collect_taps(&saved["choice"], &mut taps);
                let expected = if taps.is_empty() { 2 } else { taps.len() + 1 };
                assert_eq!(usize::from(option_count), expected);
                Some(taps)
            }
            other => panic!("unexpected choice: {other:?}"),
        }
    }

    fn answer(&mut self, option: u16) {
        if self.reload == Reload::AtEachQuestion {
            self.state = reloaded(&self.state);
        }
        act(&mut self.state, Action::ChooseEffectOption(option));
    }

    /// Answers the first question of a creature that always asks with "pay".
    fn say_pay_if_asked_first(&mut self) {
        if always_asks(self.name) {
            assert_eq!(self.question(), Some(vec![]), "pay or sacrifice");
            self.answer(0);
        }
    }

    fn life(&self) -> i32 {
        self.state.players[self.seat.index()].life
    }

    fn pool(&self) -> [u8; 6] {
        self.state.players[self.seat.index()].mana_pool
    }

    fn tapped(&self) -> Vec<ObjectId> {
        self.permanents
            .iter()
            .copied()
            .filter(|&object| self.state.objects.get(object).tapped)
            .collect()
    }

    fn assert_untouched(&self) {
        assert_eq!(self.life(), 20, "no damage without the player's choice");
        assert!(
            self.tapped().is_empty(),
            "no tap without the player's choice"
        );
        assert_eq!(self.pool(), [0; 6]);
    }

    /// The trigger has resolved, and the creature is in `expected`.
    fn assert_resolved(&mut self, expected: Zone) {
        assert_eq!(self.question(), None);
        assert_eq!(
            zone(&self.state, self.creature),
            expected,
            "{} of {:?}",
            self.name,
            self.seat
        );
    }

    fn saw(&self, viewer: PlayerId) -> ObservationV5 {
        observe_policy_v5(&self.state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap()
    }
}

/// Calls `check` with every payable row, for both seats and all reloads.
fn for_each_payable(check: impl Fn(Echo, (ObjectId, ManaColor))) {
    for (creature, permanents, color) in PAYABLE {
        for seat in SEATS {
            for reload in RELOADS {
                let game = Echo::new(start(seat), seat, creature, permanents, |_, _| {})
                    .with_reload(reload);
                let source = *game.permanents.last().unwrap();
                check(game, (source, color));
            }
        }
    }
}

// ---- Pay and decline -----------------------------------------------------------

#[test]
fn echo_is_paid_with_a_damaging_tap_the_player_chose() {
    for_each_payable(|mut game, tap| {
        game.say_pay_if_asked_first();
        assert_eq!(game.question(), Some(vec![tap]), "{}", game.name);
        game.assert_untouched();
        game.answer(0);

        assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
        assert_eq!(game.life(), 19, "the chosen ability deals 1 damage");
        assert_eq!(game.tapped(), [tap.0]);
        assert_eq!(mana(&game.state, game.seat, tap.1), 1);
        game.answer(0);

        game.assert_resolved(Zone::Battlefield);
        assert_eq!(game.life(), 19);
        assert_eq!(game.tapped(), game.permanents);
        assert_eq!(game.pool(), [0; 6]);
    });
}

#[test]
fn echo_declined_before_a_damaging_tap_costs_no_life() {
    for_each_payable(|mut game, tap| {
        game.say_pay_if_asked_first();
        assert_eq!(game.question(), Some(vec![tap]));
        game.answer(1);
        game.assert_resolved(Zone::Graveyard);
        game.assert_untouched();
    });
}

#[test]
fn echo_declined_after_a_damaging_tap_leaves_the_mana_until_the_step_ends() {
    for_each_payable(|mut game, tap| {
        game.say_pay_if_asked_first();
        assert_eq!(game.question(), Some(vec![tap]));
        game.answer(0);
        assert_eq!(game.question(), Some(vec![]));
        game.answer(1);
        game.assert_resolved(Zone::Graveyard);
        assert_eq!(game.life(), 19);
        assert_eq!(game.tapped(), [tap.0]);
        assert_eq!(game.state.step, Step::Upkeep);
        assert_eq!(mana(&game.state, game.seat, tap.1), 1);
        assert_eq!(game.pool().iter().sum::<u8>(), 1);
        run_until(
            &mut game.state,
            |state| state.step != Step::Upkeep,
            |_, _| None,
        );
        assert_eq!(game.pool(), [0; 6]);
    });
}

#[test]
fn each_damaging_tap_is_a_choice_of_its_own() {
    for seat in SEATS {
        for reload in RELOADS {
            for stop_after_one in [false, true] {
                let coasts = ["Yavimaya Coast", "Yavimaya Coast"];
                let mut game =
                    Echo::new(start(seat), seat, "Multani's Acolyte", &coasts, |_, _| {})
                        .with_reload(reload);
                let [first, second] = game.permanents[..] else {
                    panic!("two lands");
                };
                let g = ManaColor::G;
                assert_eq!(game.question(), Some(vec![(first, g), (second, g)]));
                game.assert_untouched();
                game.answer(1);
                assert_eq!(game.question(), Some(vec![(first, g)]));
                assert_eq!((game.life(), game.tapped()), (19, vec![second]));
                if stop_after_one {
                    game.answer(1);
                    game.assert_resolved(Zone::Graveyard);
                    assert_eq!((game.life(), game.tapped()), (19, vec![second]));
                    continue;
                }
                game.answer(0);
                assert_eq!(game.question(), Some(vec![]));
                assert_eq!(game.life(), 18);
                game.answer(0);
                game.assert_resolved(Zone::Battlefield);
                assert_eq!((game.life(), game.pool()), (18, [0; 6]));
            }
        }
    }
}

#[test]
fn mana_that_a_damaging_tap_adds_through_wild_growth_counts() {
    for seat in SEATS {
        let mut game = Echo::new(
            start(seat),
            seat,
            "Multani's Acolyte",
            &["Yavimaya Coast"],
            |state, lands| {
                let growth = put(state, seat, "Wild Growth", Zone::Hand);
                pool(state, seat, &[ManaColor::G], 0);
                cast(state, growth, &[Target::Object(lands[0])]);
                settled(state);
            },
        );
        let coast = game.permanents[0];
        assert_eq!(game.question(), Some(vec![(coast, ManaColor::G)]));
        game.answer(0);
        assert_eq!(game.question(), Some(vec![]));
        assert_eq!(mana(&game.state, seat, ManaColor::G), 2);
        game.answer(0);
        game.assert_resolved(Zone::Battlefield);
        assert_eq!((game.life(), game.pool()), (19, [0; 6]));
    }
}

#[test]
fn a_player_at_one_life_is_asked_and_loses_only_if_they_choose_the_tap() {
    for seat in SEATS {
        for tap in [false, true] {
            let lands = ["Forest", "Yavimaya Coast"];
            let mut game = Echo::new(start(seat), seat, "Multani's Acolyte", &lands, |_, _| {});
            game.state.players[seat.index()].life = 1;
            assert_eq!(game.question().map(|taps| taps.len()), Some(1));
            if !tap {
                game.answer(1);
                game.assert_resolved(Zone::Graveyard);
                assert_eq!(game.life(), 1);
                continue;
            }
            game.answer(0);
            // The player loses when state-based actions are next checked.
            assert_eq!(game.question(), Some(vec![]));
            assert_eq!(game.life(), 0);
            game.answer(0);
            let end = settle(&mut game.state);
            assert!(matches!(end, Some(Decision::GameOver { .. })), "{end:?}");
        }
    }
}

// ---- What stays as it was ------------------------------------------------------

#[test]
fn mana_floated_before_the_question_pays_echo_without_another_tap() {
    for seat in SEATS {
        for reload in RELOADS {
            for through_coast in [false, true] {
                let lands = ["Forest", "Yavimaya Coast"];
                let mut game = Echo::new(start(seat), seat, "Multani's Acolyte", &lands, |_, _| {});
                let coast = game.permanents[1];
                let life = if through_coast {
                    let tap = Action::ActivateManaAbilityChoice(coast, ManaColor::G);
                    act(&mut game.state, tap);
                    19
                } else {
                    pool(&mut game.state, seat, &[ManaColor::G; 2], 0);
                    20
                };
                let mut game = game.with_reload(reload);
                assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                game.answer(0);
                game.assert_resolved(Zone::Battlefield);
                assert_eq!((game.life(), game.pool()), (life, [0; 6]));
                let coast_tapped = game.tapped().contains(&coast);
                assert_eq!(coast_tapped, through_coast);
            }
        }
    }
}

#[test]
fn echo_that_needs_no_damage_never_offers_or_deals_it() {
    let boards: [(&'static str, &[&str]); 3] = [
        ("Multani's Acolyte", &["Forest", "Forest", "Yavimaya Coast"]),
        // The Forge pays generic mana with its painless {C}.
        (
            "Ghitu Slinger",
            &["Mountain", "Plains", "Battlefield Forge"],
        ),
        (
            "Karmic Guide",
            &["Plains", "Plains", "Forest", "Forest", "Brushland"],
        ),
    ];
    for (creature, lands) in boards {
        for seat in SEATS {
            for reload in RELOADS {
                let mut game =
                    Echo::new(start(seat), seat, creature, lands, |_, _| {}).with_reload(reload);
                assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                game.answer(0);
                game.assert_resolved(Zone::Battlefield);
                assert_eq!((game.life(), game.pool()), (20, [0; 6]), "{creature}");
            }
        }
    }
}

#[test]
fn echo_that_no_damaging_tap_can_complete_is_not_paid_and_deals_no_damage() {
    let boards: [(&'static str, &[&str]); 4] = [
        ("Multani's Acolyte", &["Yavimaya Coast"]),
        ("Multani's Acolyte", &["Forest", "Battlefield Forge"]),
        ("Ghitu Slinger", &["Plains", "Battlefield Forge"]),
        ("Ghitu Slinger", &["Plains", "Plains", "Yavimaya Coast"]),
    ];
    for (creature, lands) in boards {
        for seat in SEATS {
            for reload in RELOADS {
                let mut game =
                    Echo::new(start(seat), seat, creature, lands, |_, _| {}).with_reload(reload);
                game.say_pay_if_asked_first();
                game.assert_resolved(Zone::Graveyard);
                game.assert_untouched();
            }
        }
    }
}

#[test]
fn a_painland_that_cannot_make_its_color_now_is_not_offered() {
    for seat in SEATS {
        for under_blood_moon in [false, true] {
            let lands = ["Forest", "Yavimaya Coast"];
            let mut game = Echo::new(start(seat), seat, "Multani's Acolyte", &lands, |_, _| {});
            let coast = game.permanents[1];
            if under_blood_moon {
                let moon = put(&mut game.state, seat.opponent(), "Blood Moon", Zone::Hand);
                enter(&mut game.state, moon);
            } else {
                game.state.objects.get_mut(coast).tapped = true;
            }
            game.assert_resolved(Zone::Graveyard);
            assert_eq!((game.life(), game.pool()), (20, [0; 6]));
            assert_eq!(game.tapped().contains(&coast), !under_blood_moon);
        }
    }
}

// ---- What each player sees -----------------------------------------------------

/// A game in which `seat` holds `hidden`. `other` is at the bottom of their
/// library, so the two cards the other way round make a game that differs
/// only in a hidden card.
fn with_hidden_card(seat: PlayerId, [hidden, other]: [&str; 2]) -> GameState {
    let islands = [id("Island"); 20];
    let mut own = islands;
    own[0] = id(hidden);
    own[19] = id(other);
    let [first, second] = if seat == P0 {
        [own, islands]
    } else {
        [islands, own]
    };
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &first,
        &second,
        |card| CARD_DEFS[usize::from(card)].object_name.into(),
        0x1793,
        seat,
    );
    state.active_player = seat;
    state.priority_player = seat;
    state.step = Step::Main1;
    enable_public_shroud_v1(&mut state);
    let card = state.players[seat.index()].library[0];
    event::propose_and_commit(&mut state, ProposedEvent::zone_change(card, Zone::Hand));
    state
}

/// The exports of a game for `viewer`, or why there are none.
fn exports(state: &GameState, viewer: PlayerId) -> [Result<Vec<u8>, String>; 2] {
    let mut decks = [Vec::new(), Vec::new()];
    for (_, object) in state.objects.iter() {
        decks[object.owner.index()].push(object.card_def);
    }
    for deck in &mut decks {
        deck.sort_unstable();
    }
    let input = ExportInputV1 {
        state,
        journal: state.observation_journal.notes(),
        viewer,
        decklists: [&decks[0], &decks[1]],
        marks: None,
    };
    [export_v2(&input), export_v3(&input)].map(|export| {
        export
            .map(|infoset| infoset.bytes)
            .map_err(|refusal| format!("{refusal:?}"))
    })
}

/// The two games look the same to the opponent, and `seat` has the same
/// answers in both. Saving and loading changes neither player's view. (The
/// exports also read a journal that no save holds, so only live ones count.)
fn assert_same_question(games: &mut [Echo; 2]) -> Option<Vec<(ObjectId, ManaColor)>> {
    let [left, right] = games;
    let asked = left.question();
    assert_eq!(asked, right.question());
    let opponent = left.seat.opponent();
    assert_eq!(left.saw(opponent), right.saw(opponent));
    assert_eq!(
        exports(&left.state, opponent),
        exports(&right.state, opponent)
    );
    for game in [left, right] {
        let loaded = reloaded(&game.state);
        let live = SEATS.map(|viewer| game.saw(viewer));
        let rows = asked.as_ref().map(|taps| {
            let mut surface = PolicySurfaceV5::new();
            let mut state = game.state.clone();
            let decision = surface.next_decision(&mut state).unwrap();
            let rows = policy_legal_action_candidates_v5(&decision, &surface, &state).unwrap();
            let answers = if taps.is_empty() { 2 } else { taps.len() + 1 };
            assert_eq!(rows.len(), answers);
            rows
        });
        let saved = std::mem::replace(&mut game.state, loaded);
        assert_eq!(live, SEATS.map(|viewer| game.saw(viewer)));
        if let Some(rows) = rows {
            let mut surface = PolicySurfaceV5::new();
            let decision = surface.next_decision(&mut game.state).unwrap();
            let loaded = policy_legal_action_candidates_v5(&decision, &surface, &game.state);
            assert_eq!(rows, loaded.unwrap());
        }
        game.state = saved;
    }
    asked
}

#[test]
fn the_echo_questions_do_not_depend_on_a_spirit_guide_in_hand() {
    let boards: [(&'static str, &[&str], &str); 4] = [
        (
            "Ghitu Slinger",
            &["Plains", "Plains", "Battlefield Forge"],
            "Simian Spirit Guide",
        ),
        (
            "Ghitu Slinger",
            &["Plains", "Plains", "Plains"],
            "Simian Spirit Guide",
        ),
        (
            "Multani's Acolyte",
            &["Forest", "Yavimaya Coast"],
            "Elvish Spirit Guide",
        ),
        (
            "Multani's Acolyte",
            &["Forest", "Plains"],
            "Elvish Spirit Guide",
        ),
    ];
    for (creature, lands, guide) in boards {
        for seat in SEATS {
            let cards = [[guide, "Llanowar Elves"], ["Llanowar Elves", guide]];
            let mut games = cards.map(|cards| {
                let state = with_hidden_card(seat, cards);
                Echo::new(state, seat, creature, lands, |_, _| {})
            });
            // Say yes to every question: pay, each tap, pay.
            let mut asked = 0;
            while assert_same_question(&mut games).is_some() {
                asked += 1;
                for game in &mut games {
                    game.answer(0);
                }
            }
            let painland = lands
                .iter()
                .any(|land| !["Forest", "Plains"].contains(land));
            let first = usize::from(always_asks(creature));
            assert_eq!(asked, first + if painland { 2 } else { 0 });
            for game in &games {
                let stays = zone(&game.state, game.creature) == Zone::Battlefield;
                assert_eq!(stays, painland);
                assert_eq!(game.life(), if painland { 19 } else { 20 });
            }
        }
    }
}

// ---- Saves ---------------------------------------------------------------------

/// Only a game saved at the new question holds something new, the option to
/// take a damaging tap. A program that doesn't know an option refuses it.
#[test]
fn only_the_new_question_saves_the_new_option() {
    for seat in SEATS {
        let lands = ["Forest", "Yavimaya Coast"];
        let mut game = Echo::new(start(seat), seat, "Multani's Acolyte", &lands, |_, _| {});
        let save = |game: &Echo| serde_json::to_string(&game.state).unwrap();
        assert!(!save(&game).contains("EchoTap"), "before the question");
        assert_eq!(game.question().map(|taps| taps.len()), Some(1));
        let waiting = save(&game);
        assert!(waiting.contains("EchoTapV1"));
        let unknown = waiting.replace("EchoTapV1", "EchoTapUnknown");
        assert!(serde_json::from_str::<GameState>(&unknown).is_err());
        game.answer(0);
        assert_eq!(game.question(), Some(vec![]));
        assert!(!save(&game).contains("EchoTap"), "after the tap");
        game.answer(0);
        game.assert_resolved(Zone::Battlefield);
        assert!(!save(&game).contains("EchoTap"), "after the payment");
    }
}
