//! #1661: a mana ability can have a mana cost of its own. The player usually
//! pays it with colorless mana first. If the pool already holds 255 mana of
//! the color to be made, one of those has to pay instead, or the new mana has
//! no room and the game stops.
//!
//! Every position is tried for both seats, live and with a reload before each
//! decision.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::rl::legal_action_candidates_v1;
use mtg_kernel::state::{GameObject, GameState, ObjectStateV4, Step, Zone};
use mtg_kernel::surface_v2::{SurfaceAction, SurfaceDecision};

const FIVE_COLORS: [ManaColor; 5] = [
    ManaColor::W,
    ManaColor::U,
    ManaColor::B,
    ManaColor::R,
    ManaColor::G,
];

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// `player`'s first main phase, with only `source` on the battlefield.
fn scene(player: PlayerId, source: &str) -> (GameState, ObjectId) {
    let ids = vec![id("Island"); 20];
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x1661,
    );
    state.active_player = player;
    state.priority_player = player;
    state.step = Step::Main1;
    let card_def = id(source);
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[card_def as usize].object_name.into(),
        owner: player,
        controller: player,
        zone: Zone::Battlefield,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    state.players[player.index()].battlefield.push(object);
    (state, object)
}

fn next(state: &mut GameState, reload: bool) -> Decision {
    if reload {
        let saved = serde_json::to_vec(state).unwrap();
        *state = serde_json::from_slice(&saved).unwrap();
    }
    engine::advance_until_decision(state)
}

/// The mana actions the priority menu offers from `source`, in order.
fn taps(state: &GameState, decision: Decision, source: ObjectId) -> Vec<Action> {
    legal_action_candidates_v1(&SurfaceDecision::Decision(decision), state)
        .unwrap()
        .into_iter()
        .filter_map(|row| match row.surface_action {
            SurfaceAction::Action(action)
                if matches!(
                    &action,
                    Action::ActivateManaAbility(id) | Action::ActivateManaAbilityChoice(id, _)
                        if *id == source
                ) =>
            {
                Some(action)
            }
            _ => None,
        })
        .collect()
}

/// `amount` mana of one color floats, with or without enough colorless mana
/// for the cost, and the source makes each color in turn.
#[test]
fn issue1661_an_abilitys_own_cost_makes_room_for_its_mana() {
    let colorless = ManaColor::C.pool_index();
    let positions: Vec<(PlayerId, bool, ManaColor)> = [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|player| [false, true].map(|reload| (player, reload)))
        .flat_map(|(player, reload)| FIVE_COLORS.map(|held| (player, reload, held)))
        .collect();
    for (name, cost) in [
        ("Chromatic Star", 1),
        ("Prophetic Prism", 1),
        ("Giant's Boulder", 1),
        ("Barrels of Blasting Jelly", 1),
        ("Energy Refractor", 2),
    ] {
        for &(player, reload, held) in &positions {
            for (amount, floating_cost) in [(100, cost), (254, cost), (255, cost), (255, 0)] {
                let (mut state, source) = scene(player, name);
                let mut pool = [0; 6];
                pool[held.pool_index()] = amount;
                pool[colorless] = floating_cost;
                state.players[player.index()].mana_pool = pool;
                let label = format!(
                    "{name}, {player:?}, reload {reload}, {amount} {held:?}, {floating_cost} C"
                );
                let decision = next(&mut state, reload);
                assert_eq!(
                    taps(&state, decision, source),
                    FIVE_COLORS.map(|color| Action::ActivateManaAbilityChoice(source, color)),
                    "{label}"
                );
                for made in FIVE_COLORS {
                    let label = format!("{label}, makes {made:?}");
                    let mut state = state.clone();
                    engine::step(&mut state, Action::ActivateManaAbilityChoice(source, made))
                        .unwrap_or_else(|error| panic!("{label}: {error}"));
                    // `held` pays only what makes room, or all if there is no
                    // colorless mana.
                    let paid = if floating_cost == 0 {
                        cost
                    } else {
                        u8::from(held == made && amount == 255)
                    };
                    let mut left = pool;
                    left[held.pool_index()] -= paid;
                    left[colorless] -= floating_cost.saturating_sub(paid);
                    left[made.pool_index()] += 1;
                    assert_eq!(state.players[player.index()].mana_pool, left, "{label}");
                    let after = next(&mut state, reload);
                    assert!(
                        !matches!(after, Decision::Halted { .. }),
                        "{label}: {after:?}"
                    );
                }
            }
        }
    }
}
