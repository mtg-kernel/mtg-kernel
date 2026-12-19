//! Round 23 (Astra A1, the round-22 review's first finding): an admitted
//! answer whose own work crossed returns `Ok` with the interval's crossing
//! latched. The session's advance then settles it through the metered
//! surface before any legacy visibility check or other scan of the game
//! (`late_reads_v1` names the legacy checks on a crossed world), in the
//! episode session and in the CubeV1 fast session.

use super::*;
use crate::card_def::card_id_by_name;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{Counters, GameObject, GameState, ObjectStateV4, Step, Zone};
use crate::step_bound_v1::{late_reads_v1, work_exceeded_v1, STEP_BOUND_V1};

/// The session's own reset world moved to P0's declare-attackers step with
/// one untapped, unsick attacker (as the B20 production fixtures move the
/// Cube reset world to a main phase).
fn with_attacker(mut state: GameState) -> (GameState, ObjectId) {
    state.step = Step::DeclareAttackers;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.engine.combat.attackers_declared = false;
    let card_def = card_id_by_name("Voldaren Epicure").unwrap();
    let id = state.objects.push(GameObject {
        card_def,
        name: "Voldaren Epicure".to_string(),
        owner: PlayerId::P0,
        controller: PlayerId::P0,
        zone: Zone::Battlefield,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Counters::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    state.players[0].battlefield.push(id);
    (state, id)
}

/// The final attacker inclusion, answered at the bound through the
/// session's own surface and owned binding, as the session's step answers
/// it: the attack's first charge crosses and the admitted answer returns
/// `Ok`.
fn answer_crossing(
    surface: &mut PolicySurfaceV5,
    state: &mut GameState,
    revision: u64,
    attacker: ObjectId,
) {
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = STEP_BOUND_V1;
    state.engine.event_history.set_step_budget_v1(budget);
    surface
        .apply_owned(
            state,
            PolicyActionV5::ChooseAttackerInclusion {
                actor: PlayerId::P0,
                attacker,
                include: true,
            },
            revision,
            revision + 1,
        )
        .unwrap();
    assert!(
        work_exceeded_v1(state),
        "the admitted answer's work crossed"
    );
}

fn assert_bound_terminal(terminal: Option<&RlSessionTerminalV1>) {
    let reason = &terminal.expect("the bound terminal").terminal_reason;
    assert!(
        reason.starts_with("engine_halted:StepBoundExceeded:source:"),
        "{reason}"
    );
}

#[test]
fn the_episode_session_settles_a_crossed_answer_before_any_scan() {
    let session = RlEpisodeSessionV1::reset(1, 7, 4096);
    let (world, attacker) = with_attacker(session.game_state().clone());
    let mut session = session;
    session.install_fixture_state_preserving_limits_for_test(
        world,
        crate::surface_v2::PriorityModeV1::HarnessV2,
    );
    assert!(session.terminal.is_none(), "the inclusion decision is open");
    let revision = session.environment_revision;
    answer_crossing(&mut session.surface, &mut session.state, revision, attacker);
    session.environment_revision = revision + 1;
    late_reads_v1::take();
    session.advance_to_decision_or_terminal();
    let late = late_reads_v1::take();
    assert!(late.is_empty(), "work after the crossing: {late:?}");
    assert_bound_terminal(session.terminal.as_ref());
}

#[test]
fn the_cube_fast_session_settles_a_crossed_answer_before_any_scan() {
    let forest = card_id_by_name("Forest").unwrap();
    let mut session = FastActorSessionV1::reset_cube_flat_action_v1(
        7,
        123,
        8192,
        8192,
        ["custom-test-p0".to_string(), "custom-test-p1".to_string()],
        [vec![forest; 40], vec![forest; 40]],
        PlayerId::P0,
        [crate::priority_action_windows_v1::SeatPriorityWindowsV1::HarnessV2; 2],
        Some(crate::sideboard::DeckFormatV1::Limited40V1),
        false,
    )
    .unwrap();
    assert!(session.is_cube_v1());
    let (world, attacker) = with_attacker(session.game_state().clone());
    session.state = world;
    session.surface = PolicySurfaceV5::new_for_session();
    session.environment_revision = 0;
    session.policy_step_count = 0;
    session.physical_decision_count = 0;
    session.current = None;
    session.terminal = None;
    session.advance_to_decision_or_terminal();
    assert!(session.terminal.is_none(), "the inclusion decision is open");
    answer_crossing(&mut session.surface, &mut session.state, 0, attacker);
    session.environment_revision = 1;
    late_reads_v1::take();
    session.advance_to_decision_or_terminal();
    let late = late_reads_v1::take();
    assert!(late.is_empty(), "work after the crossing: {late:?}");
    assert_bound_terminal(session.terminal.as_ref());
}
