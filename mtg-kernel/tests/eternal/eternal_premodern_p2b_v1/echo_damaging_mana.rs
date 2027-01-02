//! Echo paid with mana that deals damage to its controller (#1793): the
//! colors of a painland or a Talisman, or the only mana ability of a land such
//! as Barbarian Ring. The player is asked and chooses each such tap (CR
//! 608.2g, 605.3a). The engine never makes one by itself.

use super::*;
use mtg_kernel::engine::UnsupportedMechanic;
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::infoset_v1::{export_v2, export_v3, ExportErrorV1, ExportInputV1, RefusalCodeV1};
use mtg_kernel::policy_surface_v5::PolicyDecisionV5;
use mtg_kernel::rl::{
    enable_public_shroud_v1, legal_action_candidates_v5, policy_legal_action_candidates_v5,
    ObservationV5, PendingEffectChoiceSemanticV4,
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

const PAYABLE: [Row; 10] = [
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
    // The supported Survival list plays these two together.
    (
        "Yavimaya Granger",
        &["Mountain", "Mountain", "Karplusan Forest"],
        ManaColor::G,
    ),
    // The supported Mono-Red Control list plays these two together. The
    // Ring's only mana ability deals the damage, so it has no painless tap.
    (
        "Avalanche Riders",
        &["Mountain", "Mountain", "Mountain", "Barbarian Ring"],
        ManaColor::R,
    ),
    (
        "Avalanche Riders",
        &["Mountain", "Mountain", "Mountain", "Cephalid Coliseum"],
        ManaColor::U,
    ),
];

/// These ask "pay or sacrifice" even if nothing can pay. The others are asked
/// only if the cost is payable. If damaging mana is what pays, all of them ask
/// which tap to make, and not "pay or sacrifice" before it.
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

    /// Nothing can pay: a creature that always asks is told "pay" all the same.
    fn say_pay_if_asked_in_vain(&mut self) {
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
        assert_eq!(game.question(), Some(vec![tap]));
        game.answer(1);
        game.assert_resolved(Zone::Graveyard);
        game.assert_untouched();
    });
}

#[test]
fn echo_declined_after_a_damaging_tap_leaves_the_mana_until_the_step_ends() {
    for_each_payable(|mut game, tap| {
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

/// Ancient Tomb's tap adds {C}{C} and deals 2 damage. Both mana count, also
/// while another damaging tap is asked for.
#[test]
fn ancient_tomb_pays_echo_with_two_mana_for_two_damage() {
    let c = ManaColor::C;
    for seat in SEATS {
        for reload in RELOADS {
            let game = |lands: &[&str]| {
                Echo::new(start(seat), seat, "Avalanche Riders", lands, |_, _| {})
                    .with_reload(reload)
            };
            for pay in [true, false] {
                let mut game = game(&["Mountain", "Forest", "Ancient Tomb"]);
                let tomb = game.permanents[2];
                assert_eq!(game.question(), Some(vec![(tomb, c)]));
                game.assert_untouched();
                game.answer(0);
                assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                assert_eq!((game.life(), game.tapped()), (18, vec![tomb]));
                assert_eq!(mana(&game.state, seat, c), 2);
                game.answer(u16::from(!pay));
                game.assert_resolved(if pay {
                    Zone::Battlefield
                } else {
                    Zone::Graveyard
                });
                assert_eq!(game.life(), 18);
                assert_eq!(game.pool().iter().sum::<u8>(), if pay { 0 } else { 2 });
            }

            // {R} has to come from the Karplusan Forest and two of the other
            // three mana from the Tomb, in either order.
            for tomb_first in [true, false] {
                let mut game = game(&["Plains", "Karplusan Forest", "Ancient Tomb"]);
                let forest = (game.permanents[1], ManaColor::R);
                let tomb = (game.permanents[2], c);
                assert_eq!(game.question(), Some(vec![forest, tomb]));
                game.answer(u16::from(tomb_first));
                let second = if tomb_first { forest } else { tomb };
                assert_eq!(game.question(), Some(vec![second]));
                assert_eq!(game.life(), if tomb_first { 18 } else { 19 });
                game.answer(0);
                assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                assert_eq!(game.life(), 17);
                game.answer(0);
                game.assert_resolved(Zone::Battlefield);
                assert_eq!((game.life(), game.pool()), (17, [0; 6]));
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

/// Abundant Growth gives the only Coast a painless tap for {G}, and with Wild
/// Growth either tap for {G} pays {G}{G}. The automatic payment doesn't count
/// Wild Growth, so the Coast's own tap is offered. It deals its damage once.
#[test]
fn a_damaging_tap_is_offered_beside_a_painless_one_of_the_same_color() {
    for seat in SEATS {
        for reload in RELOADS {
            let mut game = Echo::new(
                start(seat),
                seat,
                "Multani's Acolyte",
                &["Yavimaya Coast"],
                |state, lands| {
                    for name in ["Abundant Growth", "Wild Growth"] {
                        let growth = put(state, seat, name, Zone::Hand);
                        pool(state, seat, &[ManaColor::G], 0);
                        cast(state, growth, &[Target::Object(lands[0])]);
                        settled(state);
                    }
                },
            )
            .with_reload(reload);
            let coast = game.permanents[0];
            let start = game.state.engine.event_history.len();
            assert_eq!(game.question(), Some(vec![(coast, ManaColor::G)]));
            game.assert_untouched();
            game.answer(0);
            assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
            assert_eq!(mana(&game.state, seat, ManaColor::G), 2);
            game.answer(0);
            game.assert_resolved(Zone::Battlefield);
            assert_eq!((game.life(), game.pool()), (19, [0; 6]));
            let damage = payment_events(&game.state, start)
                .into_iter()
                .filter(|event| matches!(event, CommittedEvent::Damage { .. }))
                .count();
            assert_eq!(damage, 1);
        }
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
    let boards: [(&'static str, &[&str]); 6] = [
        ("Multani's Acolyte", &["Forest", "Forest", "Yavimaya Coast"]),
        (
            "Yavimaya Granger",
            &["Mountain", "Mountain", "Forest", "Karplusan Forest"],
        ),
        // Four Mountains pay, with a Ring or a Tomb first on the battlefield.
        (
            "Avalanche Riders",
            &[
                "Barbarian Ring",
                "Mountain",
                "Mountain",
                "Mountain",
                "Mountain",
            ],
        ),
        (
            "Avalanche Riders",
            &[
                "Ancient Tomb",
                "Mountain",
                "Mountain",
                "Mountain",
                "Mountain",
            ],
        ),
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
                for (name, land) in lands.iter().zip(&game.permanents) {
                    if ["Barbarian Ring", "Ancient Tomb"].contains(name) {
                        assert!(!game.tapped().contains(land), "{name}");
                    }
                }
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
                game.say_pay_if_asked_in_vain();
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

/// A Magus of the Moon that Oko made an Elk has no abilities but still makes
/// nonbasic lands Mountains (613.1d, 613.6, #1451). Yavimaya Coast then has no
/// damaging green tap to offer. Dress Down can't stand in for Oko here: it
/// would take echo from the creature too. Without the Magus the Coast is asked
/// for as always.
#[test]
fn a_painland_under_a_magus_without_abilities_offers_no_damaging_tap() {
    let (g, r) = (ManaColor::G, ManaColor::R);
    let lands = ["Forest", "Yavimaya Coast"];
    for seat in SEATS {
        for reload in RELOADS {
            for with_magus in [true, false] {
                let prepare = |state: &mut GameState, _: &[ObjectId]| {
                    if with_magus {
                        elk_magus(state, seat);
                    }
                };
                let mut game = Echo::new(start(seat), seat, "Multani's Acolyte", &lands, prepare)
                    .with_reload(reload);
                let coast = game.permanents[1];
                let types = engine::effective_subtype_ids(&game.state, coast);
                let tap = |color| {
                    let mut trial = game.state.clone();
                    next(&mut trial);
                    let action = Action::ActivateManaAbilityChoice(coast, color);
                    engine::step(&mut trial, action).is_ok()
                };
                assert_eq!(tap(g), !with_magus);
                if with_magus {
                    assert_eq!(types, [Subtype::Mountain.stable_id()]);
                    game.assert_resolved(Zone::Graveyard);
                    game.assert_untouched();
                } else {
                    assert!(types.is_empty());
                    assert!(!tap(r));
                    assert_eq!(game.question(), Some(vec![(coast, g)]));
                    game.assert_untouched();
                    game.answer(0);
                    assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                    game.answer(0);
                    game.assert_resolved(Zone::Battlefield);
                    assert_eq!((game.life(), game.pool()), (19, [0; 6]));
                }
            }
        }
    }
}

/// The Coast that is a Mountain pays the {R} of an echo cost without damage,
/// and the engine makes that tap by itself.
#[test]
fn a_painland_under_a_magus_without_abilities_pays_red_without_damage() {
    let lands = ["Forest", "Forest", "Forest", "Yavimaya Coast"];
    for seat in SEATS {
        for reload in RELOADS {
            let prepare = |state: &mut GameState, _: &[ObjectId]| elk_magus(state, seat);
            let mut game = Echo::new(start(seat), seat, "Avalanche Riders", &lands, prepare)
                .with_reload(reload);
            assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
            game.answer(0);
            game.assert_resolved(Zone::Battlefield);
            assert_eq!((game.life(), game.pool()), (20, [0; 6]));
            assert_eq!(game.tapped(), game.permanents);
        }
    }
}

/// The opponent's Magus of the Moon, which `seat`'s Oko made an Elk.
fn elk_magus(state: &mut GameState, seat: PlayerId) {
    let magus = put(state, seat.opponent(), "Magus of the Moon", Zone::Hand);
    enter(state, magus);
    let oko = put(state, seat, "Oko, Thief of Crowns", Zone::Hand);
    enter(state, oko);
    settled(state);
    activate(state, oko, 1, &[Target::Object(magus)]);
    settled(state);
    let elk = [Subtype::Elk.stable_id()];
    assert_eq!(engine::effective_subtype_ids(state, magus), elk);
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
    // Multani's Acolyte draws the next card as it enters, this Island. If it
    // drew the first land instead, the board would get a new card in its place
    // that never was in a library, and the export would be refused.
    let drawn: &[&str] = if creature == "Multani's Acolyte" {
        &["Island"]
    } else {
        &[]
    };
    let board = [&[creature][..], drawn, lands].concat();
    [[guide, "Llanowar Elves"], ["Llanowar Elves", guide]].map(|cards| {
        let state = with_hidden_card(seat, &board, cards);
        let dealt = state.objects.iter().map(|(id, _)| id).collect::<Vec<_>>();
        let game = Echo::new(state, seat, creature, lands, |_, _| {});
        for card in game.permanents.iter().chain([&game.creature]) {
            assert!(dealt.contains(card), "{creature}: {card:?} from a library");
        }
        game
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
            // Say yes to every question: the tap, then pay.
            let mut asked = 0;
            while assert_same_question(&mut games).is_some() {
                asked += 1;
                for game in &mut games {
                    game.answer(0);
                }
            }
            let painland = has_painland(lands);
            let in_vain = usize::from(always_asks(creature));
            assert_eq!(asked, if painland { 2 } else { in_vain });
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
                if !has_painland(lands) {
                    kept.say_pay_if_asked_in_vain();
                }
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

/// A tap by the position of its permanent on the board.
type Tap = (usize, ManaColor);

/// A board, the taps its first question offers, in the order of the answers,
/// and after each of them the taps the next question offers. An empty list
/// means that "pay or sacrifice" comes next. Written down from the printed
/// cards: the lands in battlefield order, and a land's colors as printed.
type Menu = (
    &'static str,
    &'static [&'static str],
    &'static [(Tap, &'static [Tap])],
);

const MENUS: [Menu; 8] = [
    (
        "Multani's Acolyte",
        &["Forest", "Yavimaya Coast"],
        &[((1, ManaColor::G), &[])],
    ),
    (
        "Ghitu Slinger",
        &["Plains", "Plains", "Battlefield Forge"],
        &[((2, ManaColor::R), &[])],
    ),
    // Both lands have to add {G}, in either order.
    (
        "Multani's Acolyte",
        &["Yavimaya Coast", "Karplusan Forest"],
        &[
            ((0, ManaColor::G), &[(1, ManaColor::G)]),
            ((1, ManaColor::G), &[(0, ManaColor::G)]),
        ],
    ),
    (
        "Multani's Acolyte",
        &["Karplusan Forest", "Yavimaya Coast"],
        &[
            ((0, ManaColor::G), &[(1, ManaColor::G)]),
            ((1, ManaColor::G), &[(0, ManaColor::G)]),
        ],
    ),
    // One land adds {R}. The other one's color can pay generic mana, and then
    // the first one still has to be tapped.
    (
        "Ghitu Slinger",
        &["Plains", "Plains", "Battlefield Forge", "Karplusan Forest"],
        &[
            ((2, ManaColor::R), &[]),
            ((2, ManaColor::W), &[(3, ManaColor::R)]),
            ((3, ManaColor::R), &[]),
            ((3, ManaColor::G), &[(2, ManaColor::R)]),
        ],
    ),
    (
        "Avalanche Riders",
        &["Forest", "Forest", "Battlefield Forge", "Karplusan Forest"],
        &[
            ((2, ManaColor::R), &[]),
            ((2, ManaColor::W), &[(3, ManaColor::R)]),
            ((3, ManaColor::R), &[]),
            ((3, ManaColor::G), &[(2, ManaColor::R)]),
        ],
    ),
    // The Ring has only its damaging {R}, the Karplusan Forest also {C}. So
    // after the Ring nothing else is needed, and after the Forest the Ring is.
    (
        "Avalanche Riders",
        &["Forest", "Forest", "Barbarian Ring", "Karplusan Forest"],
        &[
            ((2, ManaColor::R), &[]),
            ((3, ManaColor::R), &[(2, ManaColor::R)]),
            ((3, ManaColor::G), &[(2, ManaColor::R)]),
        ],
    ),
    // Two {W}: Brushland's {G} and the Forge's {R} would leave one missing.
    (
        "Karmic Guide",
        &[
            "Forest",
            "Forest",
            "Forest",
            "Brushland",
            "Battlefield Forge",
        ],
        &[
            ((3, ManaColor::W), &[(4, ManaColor::W)]),
            ((4, ManaColor::W), &[(3, ManaColor::W)]),
        ],
    ),
];

/// Each answer makes exactly the tap its place in the menu stands for, or
/// sacrifices, also in the second question of a game that needs two taps. The
/// same question in a loaded game looks the same. If the player sees the same
/// and has the same answers twice, each answer does the same both times.
#[test]
fn each_echo_answer_makes_its_own_tap_and_equal_questions_mean_the_same() {
    let mut questions: Vec<(Input, Vec<Outcome>)> = Vec::new();
    for (creature, lands, menu) in MENUS {
        for seat in SEATS {
            for reload in RELOADS {
                let mut game =
                    Echo::new(start(seat), seat, creature, lands, |_, _| {}).with_reload(reload);
                let permanents = game.permanents.clone();
                let objects = |taps: &[Tap]| {
                    taps.iter()
                        .map(|&(land, color)| (permanents[land], color))
                        .collect::<Vec<_>>()
                };
                let offered = menu.iter().map(|&(tap, _)| tap).collect::<Vec<_>>();
                assert_eq!(game.question(), Some(objects(&offered)), "{creature}");
                game.assert_untouched();
                let mut loaded = game.clone();
                loaded.state = reloaded(&game.state);
                assert_eq!(loaded.input(), game.input());

                let (input, outcomes) = game.every_answer();
                let (last, tapping) = outcomes.split_last().unwrap();
                assert_eq!(tapping.len(), menu.len());
                for (&((land, color), next), outcome) in menu.iter().zip(tapping) {
                    let mut pool = [0; 6];
                    pool[color.pool_index()] = 1;
                    let expected = Outcome {
                        tapped: vec![permanents[land]],
                        life: 19,
                        pool,
                        creature: Zone::Battlefield,
                        next: Some(objects(next)),
                    };
                    assert_eq!(*outcome, expected, "{creature}: {land} for {color:?}");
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

                // Every first tap, then the second one it needs, or declining.
                for (row, &((land, _), next)) in menu.iter().enumerate() {
                    let mut branch = game.clone();
                    branch.answer(u16::try_from(row).unwrap());
                    assert_eq!(branch.question(), Some(objects(next)));
                    let mut life = 19;
                    let mut declined = branch.clone();
                    declined.answer(1);
                    declined.assert_resolved(Zone::Graveyard);
                    assert_eq!(declined.life(), life);
                    assert_eq!(declined.tapped(), [permanents[land]]);
                    assert_eq!(declined.pool().iter().sum::<u8>(), 1);
                    if let [(second, color)] = *next {
                        questions.push(branch.every_answer());
                        branch.answer(0);
                        life = 18;
                        assert_eq!(branch.question(), Some(vec![]));
                        assert_eq!(branch.life(), life);
                        let tapped = branch.tapped();
                        assert_eq!(tapped.len(), 2);
                        assert!(tapped.contains(&permanents[second]));
                        assert!(mana(&branch.state, seat, color) > 0);
                        let mut declined = branch.clone();
                        declined.answer(1);
                        declined.assert_resolved(Zone::Graveyard);
                        assert_eq!(declined.life(), life);
                        assert_eq!(declined.pool().iter().sum::<u8>(), 2);
                    }
                    questions.push(branch.every_answer());
                    branch.answer(0);
                    branch.assert_resolved(Zone::Battlefield);
                    assert_eq!((branch.life(), branch.pool()), (life, [0; 6]));
                }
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

/// A question's place inside the effect, as the player's input gives it.
fn path(seen: &ObservationV5) -> Vec<u16> {
    let context = &seen.projection.surface.engine_context;
    let pending = context.pending_effect.as_ref().unwrap();
    match pending.choice.as_ref() {
        Some(PendingEffectChoiceSemanticV4::Options {
            structural_path, ..
        }) => structural_path.clone(),
        other => panic!("unexpected choice: {other:?}"),
    }
}

/// On one board "pay or sacrifice" and "tap the Forge" had the same answer
/// rows and the same table, so a reader without the path could not tell them
/// apart. Now the board decides which of them is asked. Slinger's controller
/// is asked for the tap at once if only the Forge's {R} can pay, and "pay or
/// sacrifice" if the cost is payable or if nothing can pay it.
#[test]
fn slinger_asks_for_the_tap_at_once_and_to_pay_only_where_no_tap_helps() {
    const TAP: &[&str] = &["Plains", "Plains", "Battlefield Forge"];
    const PAYABLE_BOARD: &[&str] = &["Plains", "Mountain", "Battlefield Forge"];
    const IN_VAIN: &[&str] = &["Plains", "Plains", "Yavimaya Coast"];
    for seat in SEATS {
        for reload in RELOADS {
            let game = |lands| {
                Echo::new(start(seat), seat, "Ghitu Slinger", lands, |_, _| {}).with_reload(reload)
            };
            let mut tap = game(TAP);
            let forge = tap.permanents[2];
            assert_eq!(tap.question(), Some(vec![(forge, ManaColor::R)]));
            tap.assert_untouched();
            let (asked, rows) = tap.input();
            // The path of the answer "pay", for a reader that has the path.
            assert_eq!((path(&asked), rows.len()), (vec![0], 2));
            tap.answer(0);
            assert_eq!(tap.question(), Some(vec![]), "pay or sacrifice");
            assert_eq!((tap.life(), tap.tapped()), (19, vec![forge]));
            let (asked_again, _) = tap.input();
            assert_eq!(path(&asked_again), [0, 0, 1]);
            tap.answer(0);
            tap.assert_resolved(Zone::Battlefield);
            assert_eq!((tap.life(), tap.pool()), (19, [0; 6]));

            for (lands, paid) in [(PAYABLE_BOARD, true), (IN_VAIN, false)] {
                for pay in [true, false] {
                    let mut control = game(lands);
                    assert_eq!(control.question(), Some(vec![]), "pay or sacrifice");
                    assert_eq!(path(&control.input().0), Vec::<u16>::new());
                    control.answer(u16::from(!pay));
                    let stays = pay && paid;
                    control.assert_resolved(if stays {
                        Zone::Battlefield
                    } else {
                        Zone::Graveyard
                    });
                    assert_eq!((control.life(), control.pool()), (20, [0; 6]));
                    assert_eq!(control.tapped().len(), if stays { 3 } else { 0 });
                }
            }
        }
    }
}

mod departed_echo {
    use super::*;

    // Elves and Survival both play Wirewood Symbiote with these three Elves.
    // Return one to reuse its entry ability while echo is on the stack.
    fn returned(seat: PlayerId, name: &'static str, lands: &[&str], reload: Reload) -> Echo {
        let mut state = start(seat);
        let symbiote = put(&mut state, seat, "Wirewood Symbiote", Zone::Battlefield);
        let mut game = Echo::new(state, seat, name, lands, |_, _| {});
        let elf = game.creature;
        activate(&mut game.state, symbiote, 0, &[Target::Object(symbiote)]);
        run_until(
            &mut game.state,
            |s| s.stack.len() == 1 && s.stack[0].source == elf && zone(s, elf) == Zone::Hand,
            |_, choice| match choice {
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert_eq!(candidates.as_slice(), &[elf]);
                    Some(Action::ChooseCostTarget(elf))
                }
                Decision::CastSpellOrPass { .. } => None,
                other => panic!("unexpected choice during the untap: {other:?}"),
            },
        );
        game.with_reload(reload)
    }

    fn question(game: &mut Echo, taps: Vec<(ObjectId, ManaColor)>) {
        assert_eq!(game.question(), Some(taps));
        let mut loaded = game.clone();
        loaded.state = reloaded(&game.state);
        for viewer in SEATS {
            let seen = game.saw(viewer);
            assert_eq!(seen, loaded.saw(viewer));
            let context = seen.projection.surface.engine_context;
            let pending = context.pending_effect.unwrap();
            assert_eq!(pending.controller, game.seat.into());
            let source = pending.source.unwrap();
            assert_eq!(source.arena_id, game.creature.0);
            assert_eq!(source.card_db_id, id(game.name));
            assert_eq!(source.zone, Zone::Battlefield);
            assert_eq!(
                source.zone_change_count + 1,
                game.state.objects.get(game.creature).zone_change_count
            );
            assert!(matches!(
                pending.choice,
                Some(PendingEffectChoiceSemanticV4::Options {
                    player,
                    option_count: 2,
                    ..
                }) if player == game.seat.into()
            ));
        }
        assert_eq!(game.input().1, loaded.input().1);
    }

    #[test]
    fn symbiote_returns_the_elf_but_its_echo_can_still_be_paid() {
        for seat in SEATS {
            for reload in RELOADS {
                for (name, cost) in [
                    ("Multani's Acolyte", 2),
                    ("Yavimaya Granger", 3),
                    ("Deranged Hermit", 5),
                ] {
                    let mut game = returned(seat, name, &["Forest"; 5][..cost], reload);
                    question(&mut game, vec![]);
                    let mut decline = game.clone();
                    decline.answer(1);
                    decline.assert_resolved(Zone::Hand);
                    decline.assert_untouched();

                    game.answer(0);
                    game.assert_resolved(Zone::Hand);
                    assert_eq!(game.tapped(), game.permanents);
                    assert_eq!(game.pool(), [0; 6]);
                }
            }
        }
    }

    #[test]
    fn returned_acolyte_still_asks_before_a_damaging_tap() {
        for seat in SEATS {
            for reload in RELOADS {
                let lands = ["Forest", "Karplusan Forest"];
                let mut game = returned(seat, "Multani's Acolyte", &lands, reload);
                let painland = game.permanents[1];
                question(&mut game, vec![(painland, ManaColor::G)]);
                game.assert_untouched();
                game.answer(0);
                question(&mut game, vec![]);
                assert_eq!((game.life(), game.tapped()), (19, vec![painland]));
                game.answer(0);
                game.assert_resolved(Zone::Hand);
                assert_eq!(game.tapped(), game.permanents);
                assert_eq!((game.life(), game.pool()), (19, [0; 6]));
            }
        }
    }

    #[test]
    fn declining_the_old_echo_cannot_sacrifice_a_new_incarnation() {
        for seat in SEATS {
            for reload in RELOADS {
                let mut game = returned(seat, "Multani's Acolyte", &["Forest"; 2], reload);
                // Model the card entering again before the old trigger resolves.
                enter(&mut game.state, game.creature);
                assert_eq!(game.question(), Some(vec![]));
                game.answer(1);
                game.assert_resolved(Zone::Battlefield);
                game.assert_untouched();
            }
        }
    }
}

// ---- Saves ---------------------------------------------------------------------

/// Only a game saved at the new question holds something new, the option to
/// take a damaging tap, and one saved right after that option was chosen,
/// before the game goes on (the next test). This program refuses an invented
/// option. What an older program does with the real one is not shown here.
#[test]
fn only_the_new_question_and_its_open_answer_save_the_new_option() {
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

/// A game saved between choosing a damaging tap and making it: the save holds
/// the chosen tap, and a game that goes on from it makes it exactly once.
#[test]
fn a_save_right_after_the_chosen_tap_makes_it_exactly_once() {
    for (creature, lands, color) in PAYABLE {
        for seat in SEATS {
            for reload in [false, true] {
                let mut game = Echo::new(start(seat), seat, creature, lands, |_, _| {});
                let source = *game.permanents.last().unwrap();
                assert_eq!(game.question(), Some(vec![(source, color)]));
                let start = game.state.engine.event_history.len();
                game.answer(0);
                let pending = game.state.engine.pending_effect.as_ref().unwrap();
                assert!(pending.choice.is_none(), "answered, and not gone on");
                game.assert_untouched();
                let saved = serde_json::to_string(&game.state).unwrap();
                assert!(saved.contains("EchoTapV1"));
                if reload {
                    game.state = reloaded(&game.state);
                }

                assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                let expected = [
                    CommittedEvent::Tap { object: source },
                    CommittedEvent::ManaAdded {
                        player: seat,
                        colors: vec![color],
                    },
                ];
                let events = payment_events(&game.state, start);
                let [tap @ .., damage] = events.as_slice() else {
                    panic!("no tap");
                };
                assert_eq!(tap, expected, "{creature}");
                assert!(matches!(damage, CommittedEvent::Damage { .. }));
                assert_eq!((game.life(), game.tapped()), (19, vec![source]));
                game.answer(0);
                game.assert_resolved(Zone::Battlefield);
                assert_eq!((game.life(), game.pool()), (19, [0; 6]));
            }
        }
    }
}

/// What a waiting question from an older program is refused with.
const NEEDS_TAP: &str = "EchoQuestionNeedsDamagingTapV1: ";

/// Boards whose echo is payable with the last land, and only with damage once
/// that land is tapped. With the last column tapped too, nothing can pay.
type OldBoard = (&'static str, &'static [&'static str], usize);

const OLD_BOARDS: [OldBoard; 4] = [
    (
        "Ghitu Slinger",
        &["Plains", "Plains", "Battlefield Forge", "Mountain"],
        2,
    ),
    (
        "Avalanche Riders",
        &["Forest", "Forest", "Forest", "Karplusan Forest", "Mountain"],
        3,
    ),
    (
        "Avalanche Riders",
        &[
            "Mountain",
            "Mountain",
            "Mountain",
            "Barbarian Ring",
            "Mountain",
        ],
        3,
    ),
    (
        "Karmic Guide",
        &[
            "Forest",
            "Forest",
            "Forest",
            "Plains",
            "Brushland",
            "Plains",
        ],
        4,
    ),
];

/// `game` as an older program left it: it asked "pay or sacrifice" although
/// only `painland` can still pay. Made by hand, by tapping the last land
/// behind the waiting question. A save that an older program really wrote is
/// not part of these tests.
fn waiting_at_the_old_question(seat: PlayerId, (creature, lands, _): OldBoard) -> Echo {
    let mut game = Echo::new(start(seat), seat, creature, lands, |_, _| {});
    assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
    let last = *game.permanents.last().unwrap();
    game.state.objects.get_mut(last).tapped = true;
    game
}

/// The same waiting question of a donated echo trigger, which carries the
/// cost in its payment. Also made by hand; `feb_tests` has a real one. Only
/// Full English Breakfast plays a card that gets one (Volrath's Shapeshifter),
/// with Karmic Guide and Ghitu Slinger to take it from. Avalanche Riders'
/// donated form is in no supported list: a guard for the shared payment only.
/// No game can be in this state: the stack item still belongs to the printed
/// creature, which has no donated trigger. An observation refuses it for that
/// alone, so only `feb_tests` asks what an observation says.
fn as_donated(game: &Echo) -> Echo {
    let payment = if game.name == "Karmic Guide" {
        "\"DonatedGuideEchoPayV1\"".to_owned()
    } else {
        let donor = id(game.name);
        format!("{{\"DonatedEchoPayV1\":{{\"donor_card_def\":{donor}}}}}")
    };
    let printed = serde_json::to_string(&game.state).unwrap();
    assert!(printed.contains("\"EchoPayV1\""));
    let mut donated = game.clone();
    donated.state = serde_json::from_str(&printed.replace("\"EchoPayV1\"", &payment)).unwrap();
    donated
}

/// Going on, answering and exporting all name the reason, and the saved bytes
/// stay as they were.
fn assert_refused_unchanged(game: &Echo) {
    let bytes = serde_json::to_vec(&game.state).unwrap();
    let halted = |decision: &Decision| {
        matches!(decision, Decision::Halted {
            mechanic: UnsupportedMechanic::EchoQuestionNeedsDamagingTapV1,
            source,
        } if *source == game.creature)
    };
    let mut state = game.state.clone();
    for _ in 0..2 {
        let shown = engine::advance_until_decision(&mut state);
        assert!(halted(&shown), "{shown:?}");
        let shown = PolicySurfaceV5::new().next_decision(&mut state).unwrap();
        assert!(
            matches!(&shown, PolicyDecisionV5::Surface(SurfaceDecision::Decision(decision))
                if halted(decision)),
            "{shown:?}"
        );
        for answer in [0, 1] {
            let refusal = engine::step(&mut state, Action::ChooseEffectOption(answer));
            let refusal = refusal.unwrap_err();
            assert!(refusal.starts_with(NEEDS_TAP), "{refusal}");
        }
    }
    for viewer in SEATS {
        for export in exports(&state, viewer) {
            match export {
                Err(ExportErrorV1::Refused { code, detail }) => {
                    assert_eq!(code, RefusalCodeV1::R3);
                    assert!(detail.starts_with(NEEDS_TAP), "{detail}");
                }
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
    }
    assert_eq!(serde_json::to_vec(&state).unwrap(), bytes);
}

/// An observation of the printed question names the reason for both viewers.
fn assert_observation_refused(game: &Echo) {
    for viewer in SEATS {
        let seen = observe_policy_v5(&game.state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1);
        let refusal = seen.unwrap_err().to_string();
        assert!(refusal.contains(NEEDS_TAP), "{refusal}");
    }
}

/// Who builds the rows of answers straight from a decision, without the
/// surface that would refuse the game first, gets the same refusal and no rows.
#[test]
fn an_old_echo_question_gives_no_answer_rows() {
    for board in OLD_BOARDS {
        for seat in SEATS {
            let old = waiting_at_the_old_question(seat, board);
            let asked = SurfaceDecision::Decision(Decision::ChooseEffectOption {
                player: seat,
                source: old.creature,
                option_count: 2,
            });
            let policy = PolicyDecisionV5::Surface(asked.clone());
            let refusals = |state: &GameState| {
                [
                    legal_action_candidates_v1(&asked, state).map(|rows| rows.len()),
                    legal_action_candidates_v5(&policy, state).map(|rows| rows.len()),
                ]
                .map(|rows| rows.map_err(|refusal| refusal.to_string()))
            };
            for state in [old.state.clone(), reloaded(&old.state)] {
                for rows in refusals(&state) {
                    let refusal = rows.unwrap_err();
                    assert!(refusal.starts_with(NEEDS_TAP), "{refusal}");
                }
            }
            // The same question with a payable cost has its two rows.
            let mut payable = old.state.clone();
            let last = *old.permanents.last().unwrap();
            payable.objects.get_mut(last).tapped = false;
            assert_eq!(refusals(&payable), [Ok(2), Ok(2)]);
        }
    }
}

/// An old waiting "pay or sacrifice" is refused by name where this program
/// asks for the damaging tap, printed and donated, kept in memory and loaded.
/// The same waiting question goes on as before if the cost is payable, or if
/// nothing can pay it.
#[test]
fn an_old_echo_question_is_refused_by_name_only_where_a_damaging_tap_is_needed() {
    for board in OLD_BOARDS {
        for seat in SEATS {
            let old = waiting_at_the_old_question(seat, board);
            for (game, printed) in [(old.clone(), true), (as_donated(&old), false)] {
                let mut loaded = game.clone();
                loaded.state = reloaded(&game.state);
                for game in [game, loaded] {
                    assert_refused_unchanged(&game);
                    if printed {
                        assert_observation_refused(&game);
                    }
                }
            }

            let last = *old.permanents.last().unwrap();
            for payable in [true, false] {
                for pay in [true, false] {
                    let mut control = old.clone();
                    let (object, tapped) = if payable {
                        (last, false)
                    } else {
                        (old.permanents[board.2], true)
                    };
                    control.state.objects.get_mut(object).tapped = tapped;
                    control.state = reloaded(&control.state);
                    assert_eq!(control.question(), Some(vec![]), "pay or sacrifice");
                    control.answer(u16::from(!pay));
                    control.assert_resolved(if pay && payable {
                        Zone::Battlefield
                    } else {
                        Zone::Graveyard
                    });
                    assert_eq!(control.life(), 20);
                }
            }
        }
    }
}

/// Another question that waits while the echo trigger is still on the stack is
/// none of this check's business, whatever can pay the echo.
#[test]
fn another_question_waiting_above_the_echo_trigger_is_not_refused() {
    for seat in SEATS {
        let lands = ["Plains", "Plains", "Battlefield Forge"];
        let mut game = Echo::new(start(seat), seat, "Ghitu Slinger", &lands, |state, _| {
            put(state, seat, "Mother of Runes", Zone::Battlefield);
        });
        let mother = controls(&game.state, seat, "Mother of Runes")[0];
        let target = Target::Object(game.creature);
        activate(&mut game.state, mother, 0, &[target]);
        for reload in [false, true] {
            if reload {
                game.state = reloaded(&game.state);
            }
            let asked = settle(&mut game.state);
            assert!(
                matches!(
                    asked,
                    Some(Decision::ChooseEffectOption {
                        option_count: 5,
                        ..
                    })
                ),
                "{asked:?}"
            );
        }
        act(&mut game.state, Action::ChooseEffectOption(0));
        let forge = game.permanents[2];
        assert_eq!(game.question(), Some(vec![(forge, ManaColor::R)]));
        game.assert_untouched();
    }
}

/// The four moments a game can be saved at. Before the trigger resolves, the
/// save holds the same program as an older one, and the tap is asked at once.
/// While the old question waits, it is refused (the test above). Right after
/// its answer "pay", before the game goes on, the save loads, and the damage
/// still needs an answer of its own. A save at the tap question goes on.
#[test]
fn a_save_before_or_after_the_old_answer_still_asks_for_the_tap() {
    for board in OLD_BOARDS {
        for seat in SEATS {
            let (creature, lands, painland) = board;
            let mut before = Echo::new(start(seat), seat, creature, lands, |_, _| {});
            let last = *before.permanents.last().unwrap();
            before.state.objects.get_mut(last).tapped = true;
            let saved = serde_json::to_string(&before.state).unwrap();
            assert!(saved.contains("EchoPayV1") && saved.contains("EchoSacrificeV1"));
            assert!(!saved.contains("EchoTapV1"));
            before.state = reloaded(&before.state);

            // The old program took the answer at a board that could not pay.
            let mut answered = Echo::new(start(seat), seat, creature, lands, |_, _| {});
            assert_eq!(answered.question(), Some(vec![]), "pay or sacrifice");
            answered.answer(0);
            let last = *answered.permanents.last().unwrap();
            assert!(!answered.state.objects.get(last).tapped, "not paid yet");
            answered.state.objects.get_mut(last).tapped = true;
            let pending = answered.state.engine.pending_effect.as_ref().unwrap();
            assert!(pending.choice.is_none(), "answered, and not gone on");
            answered.state = reloaded(&answered.state);

            for game in [before, answered] {
                for tap in [true, false] {
                    let mut game = game.clone();
                    let land = game.permanents[painland];
                    let last = *game.permanents.last().unwrap();
                    let taps = game.question().expect("a question about damaging mana");
                    let [(source, _)] = taps[..] else {
                        panic!("one tap: {taps:?}");
                    };
                    assert_eq!(source, land);
                    assert_eq!((game.life(), game.pool()), (20, [0; 6]));
                    assert_eq!(game.tapped(), [last]);
                    game.state = reloaded(&game.state);
                    game.answer(u16::from(!tap));
                    if tap {
                        assert_eq!(game.question(), Some(vec![]), "pay or sacrifice");
                        assert_eq!(game.life(), 19);
                        game.answer(0);
                    }
                    game.assert_resolved(if tap {
                        Zone::Battlefield
                    } else {
                        Zone::Graveyard
                    });
                    assert_eq!(game.life(), if tap { 19 } else { 20 });
                }
            }
        }
    }
}

mod stolen_echo {
    use super::*;

    const CARDS: [(&str, &[&str]); 5] = [
        ("Multani's Acolyte", &["Forest"; 2]),
        ("Yavimaya Granger", &["Forest"; 3]),
        ("Deranged Hermit", &["Forest"; 5]),
        ("Avalanche Riders", &["Mountain"; 4]),
        ("Ghitu Slinger", &["Mountain"; 3]),
    ];

    // The active player has priority. Their opponent casts Dominate for
    // exactly the creature's mana value.
    fn take(game: &mut Echo, lands: &[&str]) {
        let player = game.seat.opponent();
        let state = &mut game.state;
        let spell = put(state, player, "Dominate", Zone::Hand);
        let x = u8::try_from(engine::object_mana_value(state, game.creature)).unwrap();
        act(state, Action::Pass);
        pool(state, player, &[ManaColor::U; 2], 1 + x);
        cast(state, spell, &[Target::Object(game.creature)]);
        settle_with(state, |_, decision| match decision {
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            other => panic!("unexpected choice for Dominate: {other:?}"),
        });
        assert_eq!(state.objects.get(game.creature).controller, player);
        game.seat = player;
        game.permanents = lands
            .iter()
            .map(|name| put(state, player, name, Zone::Battlefield))
            .collect();
        if game.reload == Reload::BeforePayment {
            game.state = reloaded(state);
        }
    }

    fn next_upkeep(game: &mut Echo, due: bool) {
        // The turn number advances only as the starting player becomes active.
        let start = (game.state.turn, game.state.active_player);
        let player = game.seat;
        run_until(
            &mut game.state,
            |s| {
                (s.turn, s.active_player) != start
                    && s.active_player == player
                    && s.step == Step::Upkeep
            },
            |_, choice| match choice {
                Decision::ChooseEffectOption { .. } => panic!("early echo"),
                _ => None,
            },
        );
        assert_eq!(game.state.stack.len(), usize::from(due));
        if due {
            assert_eq!(game.state.stack[0].source, game.creature);
            assert_eq!(game.state.stack[0].controller, player);
        }
    }

    fn paid(owner: PlayerId, name: &'static str, lands: &[&str], reload: Reload) -> Echo {
        let mut game = Echo::new(start(owner), owner, name, lands, |_, _| {}).with_reload(reload);
        assert_eq!(game.question(), Some(vec![]));
        game.answer(0);
        game.assert_resolved(Zone::Battlefield);
        game
    }

    fn check_question(game: &mut Echo, taps: Vec<(ObjectId, ManaColor)>) {
        assert_eq!(game.question(), Some(taps));
        let views = SEATS.map(|viewer| game.saw(viewer));
        let rows = game.input().1;
        assert_eq!(rows.len(), 2);
        let mut copy = game.clone();
        copy.state = reloaded(&game.state);
        assert_eq!(views, SEATS.map(|viewer| copy.saw(viewer)));
        assert_eq!(rows, copy.input().1);
    }

    #[test]
    fn dominate_after_payment_renews_echo_once_for_either_controller() {
        for owner in SEATS {
            for reload in RELOADS {
                for (name, lands) in CARDS {
                    let mut game = paid(owner, name, lands, reload);
                    take(&mut game, lands);
                    next_upkeep(&mut game, true);
                    check_question(&mut game, vec![]);
                    let mut decline = game.clone();
                    decline.answer(1);
                    decline.assert_resolved(Zone::Graveyard);
                    assert!(decline.state.players[owner.index()]
                        .graveyard
                        .contains(&game.creature));

                    game.answer(0);
                    game.assert_resolved(Zone::Battlefield);
                    assert_eq!(game.tapped(), game.permanents);
                    next_upkeep(&mut game.clone(), false);

                    // The first controller takes it back after both paid.
                    take(&mut game, &[]);
                    assert_eq!(game.seat, owner);
                    next_upkeep(&mut game, true);
                    check_question(&mut game, vec![]);
                    game.answer(1);
                    game.assert_resolved(Zone::Graveyard);
                }
            }
        }
    }

    #[test]
    fn dominate_before_first_upkeep_moves_the_one_echo_to_the_new_controller() {
        for owner in SEATS {
            for reload in RELOADS {
                for (name, lands) in CARDS {
                    let mut state = start(owner);
                    let creature = put(&mut state, owner, name, Zone::Hand);
                    enter(&mut state, creature);
                    settle_with(&mut state, |_, choice| match choice {
                        Decision::ChooseTargets { .. } if name == "Ghitu Slinger" => {
                            Action::ChooseTarget(Target::Player(owner.opponent()))
                        }
                        other => first_answer(other),
                    });
                    let mut game = Echo {
                        state,
                        seat: owner,
                        name,
                        creature,
                        permanents: Vec::new(),
                        reload,
                    };
                    take(&mut game, lands);
                    next_upkeep(&mut game, true);
                    check_question(&mut game, vec![]);
                    game.answer(0);
                    game.assert_resolved(Zone::Battlefield);
                    next_upkeep(&mut game, false);
                }
            }
        }
    }

    #[test]
    fn stolen_acolyte_uses_the_same_damaging_mana_questions() {
        for owner in SEATS {
            for reload in RELOADS {
                let original = paid(owner, "Multani's Acolyte", &["Forest"; 2], reload);
                let mut unable = original.clone();
                take(&mut unable, &["Island"; 2]);
                next_upkeep(&mut unable, true);
                unable.assert_resolved(Zone::Graveyard);
                unable.assert_untouched();

                let mut game = original;
                take(&mut game, &["Forest", "Yavimaya Coast"]);
                next_upkeep(&mut game, true);
                let coast = game.permanents[1];
                let mut floated = game.clone();
                pool(&mut floated.state, floated.seat, &[ManaColor::G; 2], 0);
                check_question(&mut floated, vec![]);
                floated.answer(0);
                floated.assert_resolved(Zone::Battlefield);
                floated.assert_untouched();

                check_question(&mut game, vec![(coast, ManaColor::G)]);
                let mut decline = game.clone();
                decline.answer(1);
                decline.assert_resolved(Zone::Graveyard);
                decline.assert_untouched();

                game.answer(0);
                check_question(&mut game, vec![]);
                assert_eq!((game.life(), game.tapped()), (19, vec![coast]));
                game.answer(0);
                game.assert_resolved(Zone::Battlefield);
                assert_eq!(game.tapped(), game.permanents);
                assert_eq!((game.life(), game.pool()), (19, [0; 6]));
            }
        }
    }
}
