//! Priority windows that an automatic mode asked only because of mana that a Vehicle
//! doesn't have (#1519). It passes them now, as it did before in the same position
//! without the Vehicle. The play it passes over stays: the engine and
//! `EngineWindowsV1` offer it and carry it out.
//!
//! The false mana is always the {G} of a Dryad Arbor that Swift Reconfiguration made a
//! Vehicle.
use super::*;
use mtg_kernel::priority_action_windows_v1::SeatPriorityWindowsV1::{
    self, ActionWindowsEndStepV1, ActionWindowsV1, EngineWindowsV1, HarnessV2,
};
use mtg_kernel::priority_action_windows_v1::{mana_enables_action_v1, MANA_TEST_ACTIVATION_CAP_V1};
use mtg_kernel::surface::{HarnessSurfaceV1, SuppressionReason, SurfaceAction, SurfaceDecision};
use mtg_kernel::surface_v2::{HarnessSurfaceV2, PriorityModeV1, SuppressionAuditMode};

const MODES: [SeatPriorityWindowsV1; 4] = [
    HarnessV2,
    ActionWindowsV1,
    ActionWindowsEndStepV1,
    EngineWindowsV1,
];
const PALADIN: &str = "Spinewoods Paladin";
const PETAL: &str = "Lotus Petal";
const TOWER: &str = "Phyrexian Tower";

/// What an automatic mode does here.
struct Window<'a> {
    /// The whole menu: these mana abilities and these cards to plot.
    mana: &'a [ObjectId],
    plots: &'a [ObjectId],
    /// How many taps the mana test tries.
    tries: u32,
    /// Which of `MODES` ask.
    asked: [bool; 4],
    /// A play that starts here.
    play: &'a [Action],
}

/// Both players use `mode`.
fn mode_surface(mode: SeatPriorityWindowsV1) -> HarnessSurfaceV2 {
    if mode == EngineWindowsV1 {
        return HarnessSurfaceV2::new_with_priority_mode_v1(
            PriorityModeV1::EngineWindowsV1,
            SuppressionAuditMode::Full,
        );
    }
    let mut surface = HarnessSurfaceV2::new();
    surface.set_action_window_seats_v1([mode; 2]).unwrap();
    surface
}

/// Which of `MODES` ask `actor` at this window.
fn asked(state: &GameState, actor: PlayerId) -> [bool; 4] {
    MODES.map(|mode| {
        let mut surface = mode_surface(mode);
        let decision = surface.next_decision(&mut state.clone());
        let asked = surface.suppressions().is_empty();
        if asked {
            assert!(matches!(
                decision,
                SurfaceDecision::Decision(Decision::CastSpellOrPass { player, .. })
                    if player == actor
            ));
        }
        asked
    })
}

/// Whether `HarnessSurfaceV1` asks `actor` at this window. If it passes, it saw nothing
/// to do. It is the older surface and no rule for a seat, so it isn't in `MODES`.
fn older_surface_asks(state: &GameState, actor: PlayerId) -> bool {
    let mut surface = HarnessSurfaceV1::new();
    let decision = surface.next_decision(&mut state.clone());
    if let Some(first) = surface.suppressions().first() {
        assert_eq!(first.reason, SuppressionReason::NoRealOption);
        return false;
    }
    assert!(matches!(
        decision,
        SurfaceDecision::Decision(Decision::CastSpellOrPass { player, .. }) if player == actor
    ));
    true
}

/// Carries out `play` with the engine alone and through `EngineWindowsV1`. Both games
/// end the same.
fn carry_out(state: &GameState, play: &[Action]) -> GameState {
    let mut by_engine = state.clone();
    let mut by_surface = state.clone();
    let mut surface = mode_surface(EngineWindowsV1);
    for action in play {
        act(&mut by_engine, action.clone());
        surface.next_decision(&mut by_surface);
        surface
            .apply(&mut by_surface, SurfaceAction::Action(action.clone()))
            .unwrap_or_else(|error| panic!("{action:?}: {error}"));
    }
    next(&mut by_engine);
    surface.next_decision(&mut by_surface);
    assert_eq!(by_engine.state_hash(), by_surface.state_hash());
    by_engine
}

/// The window is as `expected`, and the mana test finds nothing without reaching its
/// limit. `check` looks at the game after the play.
fn check_window(state: &GameState, actor: PlayerId, expected: &Window, check: impl Fn(&GameState)) {
    for mut branch in [state.clone(), reload_mana_game(state)] {
        let Decision::CastSpellOrPass {
            player,
            castable_spells,
            mut mana_abilities,
            land_drops,
            activatable_abilities,
            plot_actions,
        } = next(&mut branch)
        else {
            panic!("expected priority");
        };
        let mut mana = expected.mana.to_vec();
        mana.sort();
        mana_abilities.sort();
        assert_eq!(player, actor);
        assert_eq!(mana_abilities, mana);
        assert_eq!(plot_actions, expected.plots);
        assert!(castable_spells.is_empty() && land_drops.is_empty());
        assert!(activatable_abilities.is_empty());

        let test = mana_enables_action_v1(&branch, actor, &mana_abilities, false);
        assert!(!test.enables && !test.cap_reached, "{test:?}");
        assert_eq!(test.activations, expected.tries, "{test:?}");
        assert_eq!(asked(&branch, actor), expected.asked);
        check(&carry_out(&branch, expected.play));
    }
}

/// With another source that has the mana, the test says yes, and not because it
/// reached its limit. `modes` says which of `MODES` ask then.
fn check_reopened(state: &GameState, actor: PlayerId, modes: [bool; 4]) {
    for mut branch in [state.clone(), reload_mana_game(state)] {
        let Decision::CastSpellOrPass { mana_abilities, .. } = next(&mut branch) else {
            panic!("expected priority");
        };
        let test = mana_enables_action_v1(&branch, actor, &mana_abilities, false);
        assert!(test.enables && !test.cap_reached, "{test:?}");
        assert_eq!(asked(&branch, actor), modes);
    }
}

/// A Dryad Arbor of `actor`'s that is a Vehicle.
fn add_arbor_vehicle(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let arbor = put(state, actor, ARBOR, Zone::Battlefield);
    let targets = [Target::Object(arbor)];
    cast_from_pool(state, actor, SWIFT, &[ManaColor::W], 0, &targets);
    arbor
}

fn check_plotted(state: &GameState, actor: PlayerId, paladin: ObjectId) {
    let card = state.objects.get(paladin);
    assert_eq!(card.zone, Zone::Exile);
    assert_eq!(card.plotted_turn, Some(state.turn));
    assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
}

/// With {G}{G}{G}{G} in the pool, Spinewoods Paladin can be plotted for {3}{G}. `main`
/// counted a fifth {G}, enough to cast it. The two modes that never look at a plot
/// (#1708) pass now, as they do beside a tapped Arbor. So does `HarnessSurfaceV1`. An
/// untapped one that is still a land has the {G}.
#[test]
fn issue1519_two_modes_pass_over_an_open_plot_beside_a_vehicle() {
    let green = [ManaColor::G; 4];
    for actor in [P0, P1] {
        for vehicle in [true, false] {
            let mut state = game(actor);
            if vehicle {
                add_arbor_vehicle(&mut state, actor);
            } else {
                let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
                state.objects.get_mut(arbor).tapped = true;
            }
            let paladin = put(&mut state, actor, PALADIN, Zone::Hand);
            pool(&mut state, actor, &green, 0);
            let window = Window {
                mana: &[],
                plots: &[paladin],
                tries: 0,
                asked: [false, true, false, true],
                play: &[Action::PlotSpell(paladin)],
            };
            check_window(&state, actor, &window, |state| {
                check_plotted(state, actor, paladin);
            });
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                next(&mut branch);
                assert!(!older_surface_asks(&branch, actor));
            }
        }

        let mut state = game(actor);
        put(&mut state, actor, ARBOR, Zone::Battlefield);
        put(&mut state, actor, PALADIN, Zone::Hand);
        pool(&mut state, actor, &green, 0);
        check_reopened(&state, actor, [true; 4]);
        for mut branch in [state.clone(), reload_mana_game(&state)] {
            next(&mut branch);
            assert!(older_surface_asks(&branch, actor));
        }
    }
}

/// Three Forests and a Lotus Petal can plot the Paladin, but only after the Petal was
/// used by hand. The mana test of `ActionWindowsV1` doesn't look for a plot. `main`
/// counted the Vehicle's {G} and offered the plot at once. A second Petal has enough
/// mana to cast the Paladin.
#[test]
fn issue1519_action_windows_pass_over_a_plot_that_a_petal_would_pay() {
    let with_petals = |actor: PlayerId, vehicle: bool, petals: usize| {
        let mut state = game(actor);
        if vehicle {
            add_arbor_vehicle(&mut state, actor);
        }
        let mut mana: Vec<ObjectId> = Vec::new();
        for name in ["Forest"; 3].into_iter().chain(vec![PETAL; petals]) {
            mana.push(put(&mut state, actor, name, Zone::Battlefield));
        }
        let paladin = put(&mut state, actor, PALADIN, Zone::Hand);
        (state, mana, paladin)
    };
    for actor in [P0, P1] {
        for vehicle in [true, false] {
            let (state, mana, paladin) = with_petals(actor, vehicle, 1);
            let petal = mana[3];
            let window = Window {
                mana: &mana,
                plots: &[],
                // The test keeps the orders of the taps apart. Three taps come before
                // the Petal is used. Its five colors go with ten ways to tap up to
                // three Forests before and after it.
                tries: 53,
                asked: [true, false, true, true],
                play: &[
                    Action::ActivateManaAbilityChoice(petal, ManaColor::G),
                    Action::PlotSpell(paladin),
                ],
            };
            check_window(&state, actor, &window, |state| {
                check_plotted(state, actor, paladin);
                assert_eq!(state.objects.get(petal).zone, Zone::Graveyard);
                assert!(mana[..3].iter().all(|&land| state.objects.get(land).tapped));
            });
        }
        let (state, ..) = with_petals(actor, false, 2);
        check_reopened(&state, actor, [true; 4]);
    }
}

/// With Crucible of Worlds a player can sacrifice Dryad Arbor to Phyrexian Tower and
/// play it again from the graveyard. The mana test of `ActionWindowsV1` doesn't look
/// for a land to play. `main` counted the Vehicle's {G} beside that of the Arbor and
/// offered Vintara Snapper for {G}{G}. A Lotus Petal has the second {G}.
#[test]
fn issue1519_action_windows_pass_over_a_land_that_a_sacrifice_would_return() {
    let with = |actor: PlayerId, vehicle: bool, petal: bool| {
        let mut state = game(actor);
        if vehicle {
            add_arbor_vehicle(&mut state, actor);
        }
        put(&mut state, actor, "Crucible of Worlds", Zone::Battlefield);
        let lands = [ARBOR, TOWER].map(|name| put(&mut state, actor, name, Zone::Battlefield));
        put(&mut state, actor, "Vintara Snapper", Zone::Hand);
        if petal {
            put(&mut state, actor, PETAL, Zone::Battlefield);
        }
        (state, lands)
    };
    for actor in [P0, P1] {
        for vehicle in [true, false] {
            let (state, lands) = with(actor, vehicle, false);
            let [arbor, tower] = lands;
            let window = Window {
                mana: &lands,
                plots: &[],
                // The Arbor, the Tower alone or with the sacrifice: three to begin
                // with, two after the Arbor, one after the Tower alone.
                tries: 6,
                asked: [true, false, true, true],
                play: &[
                    Action::ActivateManaAbilityWithCostTarget(tower, ManaColor::B, arbor),
                    Action::PlayLand(arbor),
                ],
            };
            check_window(&state, actor, &window, |state| {
                let returned = state.objects.get(arbor);
                assert_eq!(returned.zone, Zone::Battlefield);
                assert_eq!(returned.zone_change_count, 2);
                assert_eq!(mana(state, actor, ManaColor::B), 2);
            });
        }
        let (state, _) = with(actor, false, true);
        check_reopened(&state, actor, [true; 4]);
    }
}

/// Force Spike asks for {1} while it resolves, and then only what floats or pays by
/// itself counts. So a Lotus Petal has to be used before. The mana test of
/// `ActionWindowsV1` doesn't look for that payment, and the mode loses the Llanowar
/// Elves. `main` asked because Mana Leak could be cast after the Petal was tapped for
/// {U}: it counted the Vehicle's {G} as the second mana. An Island really has one.
#[test]
fn issue1519_action_windows_pass_over_a_petal_that_would_pay_for_force_spike() {
    let with = |actor: PlayerId, vehicle: bool, island: bool| {
        let opponent = opponent_of(actor);
        let mut state = game(actor);
        if vehicle {
            add_arbor_vehicle(&mut state, actor);
        }
        let petal = put(&mut state, actor, PETAL, Zone::Battlefield);
        if island {
            put(&mut state, actor, "Island", Zone::Battlefield);
        }
        put(&mut state, actor, "Mana Leak", Zone::Hand);
        let elves = put(&mut state, actor, "Llanowar Elves", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G], 0);
        cast(&mut state, elves, &[]);
        act(&mut state, Action::Pass);
        let spike = put(&mut state, opponent, "Force Spike", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::U], 0);
        cast(&mut state, spike, &[Target::Object(elves)]);
        act(&mut state, Action::Pass);
        (state, petal, elves)
    };
    for actor in [P0, P1] {
        for vehicle in [true, false] {
            let (state, petal, elves) = with(actor, vehicle, false);
            let window = Window {
                mana: &[petal],
                plots: &[],
                tries: 5,
                asked: [true, false, true, true],
                play: &[
                    Action::ActivateManaAbilityChoice(petal, ManaColor::G),
                    Action::Pass,
                    Action::Pass,
                    Action::ChooseEffectBoolean(true),
                    Action::Pass,
                    Action::Pass,
                ],
            };
            check_window(&state, actor, &window, |state| {
                assert_eq!(state.objects.get(elves).zone, Zone::Battlefield);
            });
            for mut passed in [state.clone(), reload_mana_game(&state)] {
                mode_surface(ActionWindowsV1).next_decision(&mut passed);
                assert_eq!(passed.objects.get(elves).zone, Zone::Graveyard);
                assert_eq!(passed.objects.get(petal).zone, Zone::Battlefield);
            }
        }
        let (state, ..) = with(actor, false, true);
        check_reopened(&state, actor, [true; 4]);
    }
}

/// Phyrexian Tower can sacrifice the creature that Swords to Plowshares would exile.
/// The mana test only looks for something to do with the mana, not at the sacrifice.
/// `main` counted the Vehicle's {G} and offered Tamiyo's Safekeeping. A Lotus Petal
/// has it. In the end step `ActionWindowsEndStepV1` uses the same test, and
/// `HarnessV2` never asks.
#[test]
fn issue1519_action_windows_pass_over_a_sacrifice_in_response() {
    let with = |actor: PlayerId, step: Step, vehicle: bool, petal: bool| {
        let opponent = opponent_of(actor);
        let mut state = game(actor);
        if vehicle {
            add_arbor_vehicle(&mut state, actor);
        }
        let tower = put(&mut state, actor, TOWER, Zone::Battlefield);
        let creature = put(&mut state, actor, "Thraben Inspector", Zone::Battlefield);
        if petal {
            put(&mut state, actor, PETAL, Zone::Battlefield);
        }
        put(&mut state, actor, "Tamiyo's Safekeeping", Zone::Hand);
        pass_until(&mut state, |state| state.step == step);
        assert_eq!(state.active_player, actor);
        act(&mut state, Action::Pass);
        let swords = put(&mut state, opponent, "Swords to Plowshares", Zone::Hand);
        pool(&mut state, opponent, &[ManaColor::W], 0);
        cast(&mut state, swords, &[Target::Object(creature)]);
        act(&mut state, Action::Pass);
        (state, tower, creature)
    };
    for actor in [P0, P1] {
        for (step, asked, reopened) in [
            (Step::Main1, [true, false, true, true], [true; 4]),
            (
                Step::End,
                [false, false, false, true],
                [false, true, true, true],
            ),
        ] {
            for vehicle in [true, false] {
                let (state, tower, creature) = with(actor, step, vehicle, false);
                let window = Window {
                    mana: &[tower],
                    plots: &[],
                    // {C}, or {B}{B} for the only creature.
                    tries: 2,
                    asked,
                    play: &[
                        Action::ActivateManaAbilityWithCostTarget(tower, ManaColor::B, creature),
                        Action::Pass,
                        Action::Pass,
                    ],
                };
                check_window(&state, actor, &window, |state| {
                    assert!(state.stack.is_empty());
                    assert_eq!(state.objects.get(creature).zone, Zone::Graveyard);
                    assert_eq!(state.players[actor.index()].life, 20);
                });
            }
            let (state, ..) = with(actor, step, false, true);
            check_reopened(&state, actor, reopened);
        }
    }
}

/// The mana test asks only if it would have to try a 65th tap. Four different lands
/// take exactly 64, because it keeps the orders of the taps apart: 4 + 12 + 24 + 24.
/// With the Vehicle as a fifth source `main` needed more and asked for that reason
/// alone: the hand is empty. A Lotus Petal beside Llanowar Elves is found long before.
#[test]
fn issue1519_action_windows_pass_where_only_the_limit_of_the_mana_test_asked() {
    assert_eq!(MANA_TEST_ACTIVATION_CAP_V1, 64);
    for actor in [P0, P1] {
        for vehicle in [true, false] {
            let mut state = game(actor);
            if vehicle {
                add_arbor_vehicle(&mut state, actor);
            }
            let lands = ["Plains", "Island", "Swamp", "Mountain"]
                .map(|name| put(&mut state, actor, name, Zone::Battlefield));
            let window = Window {
                mana: &lands,
                plots: &[],
                tries: 64,
                asked: [true, false, true, true],
                play: &[Action::ActivateManaAbility(lands[1])],
            };
            check_window(&state, actor, &window, |state| {
                assert!(state.objects.get(lands[1]).tapped);
                assert_eq!(mana(state, actor, ManaColor::U), 1);
            });

            put(&mut state, actor, PETAL, Zone::Battlefield);
            put(&mut state, actor, "Llanowar Elves", Zone::Hand);
            check_reopened(&state, actor, [true; 4]);
        }
    }
}
