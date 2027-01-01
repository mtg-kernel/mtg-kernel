//! Echo paid with mana that deals damage to its controller (#1793): the
//! colors of a painland or a Talisman. The player is asked and chooses each
//! such tap (CR 608.2g, 605.3a). The engine never makes one by itself.

use super::*;
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::infoset_v1::{export_v2, export_v3, ExportErrorV1, ExportInputV1, RefusalCodeV1};
use mtg_kernel::rl::{
    enable_public_shroud_v1, policy_legal_action_candidates_v5, ObservationV5,
    PendingEffectChoiceSemanticV4,
};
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

#[derive(Clone)]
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

/// Moves `name` to `zone` from the top of `seat`'s library if it lies there,
/// else puts a new card there.
fn bring(state: &mut GameState, seat: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let top = state.players[seat.index()].library.first().copied();
    let Some(card) = top.filter(|&card| name_of(state, card) == name) else {
        return put(state, seat, name, zone);
    };
    event::propose_and_commit(state, ProposedEvent::zone_change(card, zone));
    card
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
        let creature = bring(&mut state, seat, name, Zone::Hand);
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
            .map(|name| bring(&mut state, seat, name, Zone::Battlefield))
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

/// Slinger's controller taps Battlefield Forge in response to the trigger.
/// Only its {R} pays the cost, and the Forge is no longer there to be asked for.
#[test]
fn battlefield_forge_tapped_in_response_decides_slingers_echo() {
    for seat in SEATS {
        for reload in RELOADS {
            for color in [ManaColor::R, ManaColor::W] {
                for pay in [true, false] {
                    let lands = ["Plains", "Plains", "Battlefield Forge"];
                    let mut game = Echo::new(start(seat), seat, "Ghitu Slinger", &lands, |_, _| {});
                    let forge = game.permanents[2];
                    let tap = Action::ActivateManaAbilityChoice(forge, color);
                    act(&mut game.state, tap);
                    assert_eq!((game.life(), game.tapped()), (19, vec![forge]));
                    let mut game = game.with_reload(reload);
                    assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                    assert_eq!(mana(&game.state, seat, color), 1);
                    game.answer(u16::from(!pay));

                    let paid = pay && color == ManaColor::R;
                    game.assert_resolved(if paid {
                        Zone::Battlefield
                    } else {
                        Zone::Graveyard
                    });
                    assert_eq!(game.life(), 19, "only the tap in response dealt damage");
                    assert_eq!(mana(&game.state, seat, color), u8::from(!paid));
                    assert_eq!(game.pool().iter().sum::<u8>(), u8::from(!paid));
                    let tapped = if paid {
                        game.permanents.clone()
                    } else {
                        vec![forge]
                    };
                    assert_eq!(game.tapped(), tapped);
                }
            }
        }
    }
}

/// The taps, added mana and damage since `start`, in order.
fn payment_events(state: &GameState, start: usize) -> Vec<CommittedEvent> {
    let history = state.engine.event_history.range_v2(start..);
    history
        .iter()
        .filter(|event| {
            matches!(
                event,
                CommittedEvent::Tap { .. }
                    | CommittedEvent::ManaAdded { .. }
                    | CommittedEvent::Damage { .. }
            )
        })
        .cloned()
        .collect()
}

/// The exact taps of payments that need no damage. The planner pays colored
/// symbols first and generic mana after them, each with the first permanent
/// on the battlefield that can, and a Treasure's mana comes before the lands.
#[test]
fn echo_payments_without_damage_make_the_same_taps_in_the_same_order() {
    use ManaColor::{C, G, R, W};
    type Paid = (
        &'static str,
        &'static [&'static str],
        &'static [(usize, ManaColor)],
    );
    const PAID: [Paid; 5] = [
        (
            "Multani's Acolyte",
            &["Yavimaya Coast", "Forest", "Forest"],
            &[(1, G), (2, G)],
        ),
        (
            "Ghitu Slinger",
            &["Plains", "Mountain", "Battlefield Forge"],
            &[(1, R), (0, W), (2, C)],
        ),
        (
            "Karmic Guide",
            &["Brushland", "Forest", "Plains", "Forest", "Plains"],
            &[(2, W), (4, W), (0, C), (1, G), (3, G)],
        ),
        (
            "Avalanche Riders",
            &["Forest", "Karplusan Forest", "Mountain", "Forest"],
            &[(2, R), (0, G), (1, C), (3, G)],
        ),
        (
            "Multani's Acolyte",
            &["Yavimaya Coast", "Forest", "Treasure Token"],
            &[(2, G), (1, G)],
        ),
    ];
    for (creature, permanents, taps) in PAID {
        for seat in SEATS {
            for reload in RELOADS {
                let game = Echo::new(start(seat), seat, creature, permanents, |state, put| {
                    for (name, &object) in permanents.iter().zip(put) {
                        state.objects.get_mut(object).v4.is_token = *name == "Treasure Token";
                    }
                });
                let mut game = game.with_reload(reload);
                let start = game.state.engine.event_history.len();
                assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                assert!(payment_events(&game.state, start).is_empty(), "only asked");
                game.answer(0);
                game.assert_resolved(Zone::Battlefield);
                let expected = taps
                    .iter()
                    .flat_map(|&(index, color)| {
                        [
                            CommittedEvent::Tap {
                                object: game.permanents[index],
                            },
                            CommittedEvent::ManaAdded {
                                player: seat,
                                colors: vec![color],
                            },
                        ]
                    })
                    .collect::<Vec<_>>();
                assert_eq!(payment_events(&game.state, start), expected, "{creature}");
                assert_eq!((game.life(), game.pool()), (20, [0; 6]));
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
/// only in a hidden card. `board` is on top of the library: an export needs
/// every card to come from a library through recorded moves.
fn with_hidden_card(seat: PlayerId, board: &[&str], [hidden, other]: [&str; 2]) -> GameState {
    let islands = [id("Island"); 20];
    let mut own = islands;
    own[0] = id(hidden);
    for (slot, name) in own[1..].iter_mut().zip(board) {
        *slot = id(name);
    }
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

/// The two exports of a game for `viewer`, or the refusal of each.
fn exports(state: &GameState, viewer: PlayerId) -> [Result<Vec<u8>, ExportErrorV1>; 2] {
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
    [export_v2(&input), export_v3(&input)].map(|export| export.map(|infoset| infoset.bytes))
}

/// An echo board and the Spirit Guide that could add the missing color.
const GUIDE_BOARDS: [(&str, &[&str], &str); 4] = [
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

fn has_painland(lands: &[&str]) -> bool {
    lands
        .iter()
        .any(|land| !["Forest", "Plains"].contains(land))
}

/// Two games that differ only in a hidden card: in the first one `seat`
/// holds `guide`, in the second one it is at the bottom of their library.
fn with_and_without_guide(
    seat: PlayerId,
    creature: &'static str,
    lands: &[&str],
    guide: &str,
) -> [Echo; 2] {
    let board = [&[creature][..], lands].concat();
    [[guide, "Llanowar Elves"], ["Llanowar Elves", guide]].map(|cards| {
        let state = with_hidden_card(seat, &board, cards);
        Echo::new(state, seat, creature, lands, |_, _| {})
    })
}

/// The opponent's view and both exports are the same. Each export has to
/// succeed: two equal refusals would show nothing.
fn assert_opponent_sees_no_difference([left, right]: &[Echo; 2]) {
    let opponent = left.seat.opponent();
    assert_eq!(left.saw(opponent), right.saw(opponent));
    let [left, right] = [left, right].map(|game| {
        exports(&game.state, opponent)
            .map(|export| export.unwrap_or_else(|refusal| panic!("no export: {refusal:?}")))
    });
    assert!(left.iter().all(|bytes| !bytes.is_empty()));
    assert_eq!(left, right);
}

/// The two games look the same to the opponent, and `seat` has the same
/// answers in both. Saving and loading changes neither player's view. (The
/// exports also read a journal that no save holds, so only live ones count.)
fn assert_same_question(games: &mut [Echo; 2]) -> Option<Vec<(ObjectId, ManaColor)>> {
    let asked = games[0].question();
    assert_eq!(asked, games[1].question());
    assert_opponent_sees_no_difference(games);
    for game in games {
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
    for (creature, lands, guide) in GUIDE_BOARDS {
        for seat in SEATS {
            let mut games = with_and_without_guide(seat, creature, lands, guide);
            // Say yes to every question: pay, each tap, pay.
            let mut asked = 0;
            while assert_same_question(&mut games).is_some() {
                asked += 1;
                for game in &mut games {
                    game.answer(0);
                }
            }
            let painland = has_painland(lands);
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

/// From the trigger to the first question or the sacrifice, the opponent
/// can't tell at any priority pass whether a Spirit Guide is in the hand.
#[test]
fn the_opponent_sees_no_spirit_guide_at_any_priority_pass_before_the_question() {
    for (creature, lands, guide) in GUIDE_BOARDS {
        for seat in SEATS {
            let mut games = with_and_without_guide(seat, creature, lands, guide);
            for holder in [seat, seat.opponent()] {
                let [left, right] = games.each_mut().map(|game| {
                    let decision = next(&mut game.state);
                    let Decision::CastSpellOrPass { player, .. } = decision else {
                        panic!("expected priority, got {decision:?}");
                    };
                    assert_eq!(player, holder);
                    assert_eq!(game.state.stack.len(), 1, "the trigger still waits");
                    priority(&mut game.state)
                });
                // Only the player who holds the Guide can use it.
                assert_eq!(left == right, holder != seat);
                assert_opponent_sees_no_difference(&games);
                for game in &mut games {
                    act(&mut game.state, Action::Pass);
                }
            }
            // Both passes are done, so the trigger resolves now.
            let asked = assert_same_question(&mut games);
            let expected = always_asks(creature) || has_painland(lands);
            assert_eq!(asked.is_some(), expected);
        }
    }
}

/// The two games begin to differ for the opponent when the Guide is exiled
/// for mana, which everyone sees, and not before. Its mana then pays echo
/// without damage.
#[test]
fn a_spirit_guide_exiled_before_the_question_is_where_the_games_part() {
    for (creature, lands, guide) in GUIDE_BOARDS {
        for seat in SEATS {
            for reload in RELOADS {
                let games = with_and_without_guide(seat, creature, lands, guide);
                assert_opponent_sees_no_difference(&games);
                let [mut used, mut kept] = games;
                let card = *used.state.players[seat.index()]
                    .hand
                    .iter()
                    .find(|&&card| name_of(&used.state, card) == guide)
                    .unwrap();
                activate(&mut used.state, card, 0, &[]);
                assert_eq!(zone(&used.state, card), Zone::Exile);
                assert_eq!(used.pool().iter().sum::<u8>(), 1);
                assert_ne!(used.saw(seat.opponent()), kept.saw(seat.opponent()));

                // With the Guide's mana floating, the cost is payable.
                let mut used = used.with_reload(reload);
                assert_eq!(used.question(), Some(vec![]), "pay or sacrifice");
                used.answer(0);
                used.assert_resolved(Zone::Battlefield);
                assert_eq!((used.life(), used.pool()), (20, [0; 6]));
                if has_painland(lands) {
                    let painland = used.permanents.last().unwrap();
                    assert!(!used.tapped().contains(painland));
                }

                // Without it, the other game goes on as before.
                kept.say_pay_if_asked_first();
                let taps = kept.question().map(|taps| taps.len());
                assert_eq!(taps, has_painland(lands).then_some(1));
            }
        }
    }
}

/// A loaded game has no exports, because no save holds the record of who saw
/// each move. Every one is refused with this reason, whatever is in the hand.
#[test]
fn a_loaded_echo_question_has_no_exports_for_a_named_reason() {
    const NO_RECORD: &str = "event-time visibility provenance unavailable for infoset v2";
    for (creature, lands, guide) in GUIDE_BOARDS {
        for seat in SEATS {
            for mut game in with_and_without_guide(seat, creature, lands, guide) {
                if game.question().is_none() {
                    continue;
                }
                let loaded = reloaded(&game.state);
                for viewer in SEATS {
                    for export in exports(&loaded, viewer) {
                        match export {
                            Err(ExportErrorV1::Refused { code, detail }) => {
                                assert_eq!(code, RefusalCodeV1::R2);
                                assert_eq!(detail, NO_RECORD);
                            }
                            other => panic!("expected a refusal, got {other:?}"),
                        }
                    }
                }
            }
        }
    }
}

// ---- What the answers mean -----------------------------------------------------

/// All that the player who answers sees, and their answers in order.
type Input = (ObservationV5, Vec<ActionSemanticV1>);

/// What an answer did, up to the next question or the end of the trigger.
#[derive(Debug, PartialEq)]
struct Outcome {
    tapped: Vec<ObjectId>,
    life: i32,
    pool: [u8; 6],
    creature: Zone,
    next: Option<Vec<(ObjectId, ManaColor)>>,
}

impl Echo {
    fn input(&self) -> Input {
        let mut surface = PolicySurfaceV5::new();
        let mut state = self.state.clone();
        let decision = surface.next_decision(&mut state).unwrap();
        let rows = policy_legal_action_candidates_v5(&decision, &surface, &state)
            .unwrap()
            .into_iter()
            .map(|row| row.record.semantic)
            .collect::<Vec<_>>();
        for (index, row) in rows.iter().enumerate() {
            let ActionSemanticV1::ChooseEffectOption {
                option_index,
                option_count,
                ..
            } = row
            else {
                panic!("unexpected answer: {row:?}");
            };
            assert_eq!(usize::from(*option_index), index);
            assert_eq!(usize::from(*option_count), rows.len());
        }
        let seen = observe_policy_v5(&state, &surface, self.seat, 0, 0, 0, 1).unwrap();
        (seen, rows)
    }

    /// The input of the waiting question, and what each answer does in a copy
    /// of the game.
    fn every_answer(&self) -> (Input, Vec<Outcome>) {
        let input = self.input();
        let outcomes = (0..input.1.len())
            .map(|row| {
                let mut copy = self.clone();
                copy.answer(u16::try_from(row).unwrap());
                let next = copy.question();
                Outcome {
                    tapped: copy.tapped(),
                    life: copy.life(),
                    pool: copy.pool(),
                    creature: zone(&copy.state, copy.creature),
                    next,
                }
            })
            .collect();
        (input, outcomes)
    }
}

/// A board and the taps its first question about damaging mana offers.
type Menu = (
    &'static str,
    &'static [&'static str],
    &'static [(usize, ManaColor)],
);

const MENUS: [Menu; 5] = [
    (
        "Multani's Acolyte",
        &["Forest", "Yavimaya Coast"],
        &[(1, ManaColor::G)],
    ),
    (
        "Ghitu Slinger",
        &["Plains", "Plains", "Battlefield Forge"],
        &[(2, ManaColor::R)],
    ),
    // Both lands have to add {G}, in either order.
    (
        "Multani's Acolyte",
        &["Yavimaya Coast", "Karplusan Forest"],
        &[(0, ManaColor::G), (1, ManaColor::G)],
    ),
    (
        "Multani's Acolyte",
        &["Karplusan Forest", "Yavimaya Coast"],
        &[(0, ManaColor::G), (1, ManaColor::G)],
    ),
    // One land adds {R}. The other one's color can pay generic mana.
    (
        "Ghitu Slinger",
        &["Plains", "Plains", "Battlefield Forge", "Karplusan Forest"],
        &[
            (2, ManaColor::R),
            (2, ManaColor::W),
            (3, ManaColor::R),
            (3, ManaColor::G),
        ],
    ),
];

/// Each answer taps exactly the land it stands for, or sacrifices. If the
/// player sees the same and has the same answers twice, each answer does the
/// same both times.
#[test]
fn each_echo_answer_taps_its_own_land_and_equal_questions_mean_the_same() {
    let mut questions: Vec<(Input, Vec<Outcome>)> = Vec::new();
    for (creature, lands, menu) in MENUS {
        for seat in SEATS {
            for reload in RELOADS {
                let mut game =
                    Echo::new(start(seat), seat, creature, lands, |_, _| {}).with_reload(reload);
                if always_asks(creature) {
                    assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                    questions.push(game.every_answer());
                    game.answer(0);
                }

                let taps = game.question().expect("a question about damaging mana");
                let expected = menu
                    .iter()
                    .map(|&(land, color)| (game.permanents[land], color))
                    .collect::<Vec<_>>();
                assert_eq!(taps.len(), expected.len());
                assert!(expected.iter().all(|tap| taps.contains(tap)), "{taps:?}");
                let lands_of = |taps: &[(ObjectId, ManaColor)]| {
                    taps.iter().map(|&(land, _)| land).collect::<Vec<_>>()
                };
                assert_eq!(lands_of(&taps), lands_of(&expected), "battlefield order");

                let (input, outcomes) = game.every_answer();
                let (last, tapping) = outcomes.split_last().unwrap();
                assert_eq!(tapping.len(), taps.len());
                for (&(land, color), outcome) in taps.iter().zip(tapping) {
                    let mut pool = [0; 6];
                    pool[color.pool_index()] = 1;
                    assert_eq!(outcome.tapped, [land]);
                    assert_eq!((outcome.life, outcome.pool), (19, pool));
                    assert_eq!(outcome.creature, Zone::Battlefield);
                    assert!(outcome.next.is_some(), "the player can still decline");
                }
                let sacrificed = Outcome {
                    tapped: vec![],
                    life: 20,
                    pool: [0; 6],
                    creature: Zone::Graveyard,
                    next: None,
                };
                assert_eq!(*last, sacrificed);
                questions.push((input, outcomes));

                game.answer(0);
                while game.question().is_some() {
                    questions.push(game.every_answer());
                    game.answer(0);
                }
                game.assert_resolved(Zone::Battlefield);
            }
        }
    }

    let mut repeated = 0;
    for (index, (input, outcomes)) in questions.iter().enumerate() {
        for (other, others) in &questions[index + 1..] {
            if input == other {
                assert_eq!(outcomes, others);
                repeated += 1;
            }
        }
    }
    assert!(repeated > 0, "a loaded game asks the same again");
}

/// Ghitu Slinger's first two questions have the same answer rows, and nothing
/// on the table has changed between them. What the player sees differs in one
/// place only, the path of the question inside the effect. A reader that
/// leaves the path out can't tell "pay" from "tap the Forge".
#[test]
fn only_the_path_tells_slingers_first_two_echo_questions_apart() {
    fn path(seen: &mut ObservationV5) -> &mut Vec<u16> {
        let context = &mut seen.projection.surface.engine_context;
        let pending = context.pending_effect.as_mut().unwrap();
        match pending.choice.as_mut() {
            Some(PendingEffectChoiceSemanticV4::Options {
                structural_path, ..
            }) => structural_path,
            other => panic!("unexpected choice: {other:?}"),
        }
    }

    for seat in SEATS {
        for reload in RELOADS {
            let lands = ["Plains", "Plains", "Battlefield Forge"];
            let mut game = Echo::new(start(seat), seat, "Ghitu Slinger", &lands, |_, _| {})
                .with_reload(reload);
            let forge = game.permanents[2];
            assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
            let (mut pay, pay_rows) = game.input();
            game.answer(0);
            assert_eq!(game.question(), Some(vec![(forge, ManaColor::R)]));
            game.assert_untouched();
            let (mut tap, tap_rows) = game.input();
            game.answer(0);
            assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
            let (pay_again, again_rows) = game.input();

            assert_eq!(pay_rows.len(), 2);
            assert_eq!(pay_rows, tap_rows);
            assert_eq!(pay_rows, again_rows);
            assert_ne!(pay, tap);
            assert_ne!(tap, pay_again);
            assert_ne!(pay, pay_again);

            path(&mut pay).clone_from(path(&mut tap));
            pay.visible_projection_hash = tap.visible_projection_hash;
            assert_eq!(pay, tap, "only the path differs");
        }
    }
}

// ---- Saves ---------------------------------------------------------------------

/// Only a game saved at the new question holds something new, the option to
/// take a damaging tap. This program refuses an invented option. What an
/// older program does with the real one is not shown here.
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
