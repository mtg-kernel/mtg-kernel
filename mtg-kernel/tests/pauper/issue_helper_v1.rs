//! The test migration helper (`common/issue_v1.rs`, T17) answers as a driver
//! caller does: the world keeps exactly what the driver's advance left, and a
//! terminal the driver returns admits no answer.

use crate::issue_v1;
use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, UnsupportedMechanic};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::PlayerId;
use mtg_kernel::state::{GameState, Step, Target};

fn card(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("card {name:?} not found"))
}

/// P0 in its first main phase with a Mountain and a Lightning Bolt in hand.
fn ready() -> GameState {
    let (mountain, bolt) = (card("Mountain"), card("Lightning Bolt"));
    let mut state = GameState::new_from_libraries(
        &[
            mountain, bolt, mountain, bolt, mountain, bolt, mountain, bolt,
        ],
        &[mountain; 8],
        |id| CARD_DEFS[id as usize].name.to_string(),
        7,
    );
    for _ in 0..7 {
        event::propose_and_commit(&mut state, ProposedEvent::draw(PlayerId::P0));
        event::propose_and_commit(&mut state, ProposedEvent::draw(PlayerId::P1));
    }
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.step = Step::Main1;
    state
}

fn in_hand(state: &GameState, def: u16) -> mtg_kernel::ids::ObjectId {
    state.players[0]
        .hand
        .iter()
        .copied()
        .find(|&id| state.objects.get(id).card_def == def)
        .expect("the card is in hand")
}

#[test]
fn a_driver_halt_stays_on_the_world_and_admits_no_answer() {
    let mut state = ready();
    let mountain = in_hand(&state, card("Mountain"));
    issue_v1::step(&mut state, Action::PlayLand(mountain)).unwrap();
    let bolt = in_hand(&state, card("Lightning Bolt"));
    issue_v1::step(&mut state, Action::CastSpell(bolt)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseTargets { .. }
    ));
    // An inconsistent pending cast: the driver's next advance halts on it.
    state.engine.pending_cast.as_mut().unwrap().kicked = None;
    let mut driven = state.clone();
    let halted = engine::advance_until_decision(&mut driven);
    assert!(
        matches!(
            halted,
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                ..
            }
        ),
        "{halted:?}"
    );
    // The helper leaves exactly the driver's world, and answers nothing.
    let refusal = issue_v1::step(
        &mut state,
        Action::ChooseTarget(Target::Player(PlayerId::P1)),
    )
    .unwrap_err();
    assert!(refusal.contains("terminal"), "{refusal}");
    assert_eq!(state, driven);
    assert_eq!(state.engine.halted, driven.engine.halted);
}
