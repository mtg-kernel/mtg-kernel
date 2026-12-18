//! Private bridge from the controlled London opening to a fresh fast session.
use super::*;
use crate::human_opening_v1::HumanOpeningV1;

pub(crate) fn build_opening_state_v1(
    mainboards: &[Vec<u16>; 2],
    pair_environment_seed: u64,
    starting_player: PlayerId,
    deck_format: Option<crate::sideboard::DeckFormatV1>,
) -> Result<(SessionDeckHashesV1, crate::state::GameState), String> {
    build_session_deck_pair_state_from_explicit_decks(
        mainboards,
        pair_environment_seed,
        Some(starting_player),
        deck_format,
    )
    .map_err(|error| error.to_string())
}

fn enable_cube_rules(state: &mut crate::state::GameState) -> Result<(), String> {
    crate::combat_damage_v1::enable_foundations_combat_v1(state)?;
    crate::rl::enable_public_shroud_v1(state);
    Ok(())
}

// Select the same rules before a fixture stages any decisions or combat.
#[cfg(all(test, feature = "eternal-fixtures"))]
pub(crate) fn cube_client_state_for(actor: PlayerId) -> crate::state::GameState {
    let mut state = crate::policy_observation_v6::tests::ready_state_for(actor);
    enable_cube_rules(&mut state).unwrap();
    state.enable_hand_knowledge_by_name_v2();
    state
}

impl FastActorSessionV1 {
    pub(crate) fn from_human_opening_v1(opening: HumanOpeningV1) -> Result<Self, String> {
        let mut parts = opening.into_ready_parts()?;
        let mut surface = match parts.deck_format {
            None => PolicySurfaceV5::new_for_session(),
            Some(crate::sideboard::DeckFormatV1::Limited40V1) => {
                PolicySurfaceV5::new_with_priority_mode_v1(
                    crate::surface_v2::PriorityModeV1::EngineWindowsV1,
                    SuppressionAuditMode::Off,
                )
            }
        };
        // Match the Cube reset before the first advance, retaining the human
        // client's engine priority windows and stack limit.
        let flat_action_contract_mode = if parts.cube {
            enable_cube_rules(&mut parts.state)?;
            if trigger_order_next_gate_v1(parts.deck_format) {
                surface.set_limited40_trigger_order_next_v1();
            }
            FlatActionContractModeV1::CubeV1
        } else {
            FlatActionContractModeV1::V3
        };
        let mut session = Self {
            deck_ids: parts.deck_ids,
            deck_hashes: parts.deck_hashes,
            episode_id: parts.episode_id,
            max_physical_decisions: parts.max_physical_decisions,
            max_policy_steps: parts.max_policy_steps,
            max_stack_objects: parts.max_stack_objects,
            state: parts.state,
            surface,
            environment_revision: 0,
            policy_step_count: 0,
            physical_decision_count: 0,
            current: None,
            flat_action_contract_mode,
            v3_spell_target_reference_adapter: false,
            #[cfg(feature = "gameplay-decision-trace-v1")]
            trace_pending: crate::gameplay_trace_v1::TraceSlot::default(),
            flat_action_cache_spare: None,
            flat_action_cache_spare_v2: None,
            pauper_london_v1: None,
            terminal: None,
        };
        session.advance_to_decision_or_terminal();
        Ok(session)
    }

    /// Replace the initial position without replacing the opening's surface,
    /// contract or limits. The new position must issue its own first decision.
    #[cfg(all(test, feature = "eternal-fixtures"))]
    pub(crate) fn install_cube_client_position_for_test(&mut self, state: crate::state::GameState) {
        assert_eq!(self.policy_step_count, 0);
        assert!(self.current.is_some());
        assert_eq!(
            self.surface.harness_surface().priority_mode_v1(),
            crate::surface_v2::PriorityModeV1::EngineWindowsV1
        );
        assert_eq!(
            self.max_stack_objects,
            crate::cube_pod_runner_v1::A2_GAME_CAPS.max_stack_objects
        );
        assert!(self.state.engine.combat.foundations_v1.is_some() && self.state.public_shroud_v1);
        assert!(state.engine.combat.foundations_v1.is_some() && state.public_shroud_v1);
        assert_eq!(
            self.state.hand_knowledge_by_name_v2,
            state.hand_knowledge_by_name_v2
        );
        self.state = state;
        self.current = None;
        self.surface.reset_harness_context_for_test();
        self.advance_to_decision_or_terminal();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_def::card_id_by_name;

    #[test]
    fn human_opening_keep_seven_changes_only_legacy_pregame_draw_counters() {
        let mainboards = [
            vec![card_id_by_name("Mountain").unwrap(); 60],
            vec![card_id_by_name("Island").unwrap(); 60],
        ];
        for starting in [PlayerId::P0, PlayerId::P1] {
            let decks = ["Human".into(), "Model".into()];
            let mut legacy=FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_v1(
                1,99,256,8192,decks.clone(),mainboards.clone(),starting).unwrap();
            let mut opening = HumanOpeningV1::new(
                1,
                99,
                256,
                8192,
                decks,
                mainboards.clone(),
                starting,
                PlayerId::P0,
            )
            .unwrap();
            opening.keep().unwrap();
            let fresh = opening.into_session().unwrap();
            for seat in [PlayerId::P0, PlayerId::P1] {
                assert_eq!(legacy.state.players[seat.index()].draws_this_turn, 7);
                assert_eq!(fresh.state.players[seat.index()].draws_this_turn, 0);
                // Existing fixed reset behavior remains unchanged. The native
                // human path deliberately removes its pregame draw feature.
                legacy.state.players[seat.index()].draws_this_turn = 0;
            }
            assert_eq!(
                serde_json::to_vec(&fresh.state).unwrap(),
                serde_json::to_vec(&legacy.state).unwrap()
            );
            assert_eq!(fresh.current_response(), legacy.current_response());
            let FastActorResponseV1::Decision(decision) = fresh.current_response() else {
                panic!("opening must reach a playable decision");
            };
            let mut projector =
                crate::human_bo3_v1::HumanDecisionProjectorV1::new(decision.acting_player);
            let visible = projector.project_current(&fresh, decision).unwrap();
            assert!(!visible.actions.is_empty());
            assert_eq!(fresh.state.starting_player, starting);
            assert_eq!(fresh.state.players[starting.index()].hand.len(), 7);
            assert_eq!(
                fresh.state.players[starting.opponent().index()].hand.len(),
                7
            );
        }
    }

    #[test]
    fn human_opening_mulligan_retains_first_draw_and_turn_counters() {
        let mainboards = [
            vec![card_id_by_name("Mountain").unwrap(); 60],
            vec![card_id_by_name("Island").unwrap(); 60],
        ];
        for starting in [PlayerId::P0, PlayerId::P1] {
            for human in [PlayerId::P0, PlayerId::P1] {
                let opening = HumanOpeningV1::new(
                    1,
                    100,
                    256,
                    8192,
                    ["Human".into(), "Model".into()],
                    mainboards.clone(),
                    starting,
                    human,
                )
                .unwrap();
                assert_first_main_after_mulligan(opening, starting, human);
            }
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn cube_limited_opening_retains_first_draw_and_turn_counters() {
        let decks = [
            vec![card_id_by_name("Mountain").unwrap(); 40],
            vec![card_id_by_name("Island").unwrap(); 40],
        ];
        for human in [PlayerId::P0, PlayerId::P1] {
            let opening = HumanOpeningV1::new_cube_limited(
                1,
                100,
                crate::cube_pod_runner_v1::A2_GAME_CAPS,
                decks.clone(),
                human,
            )
            .unwrap();
            assert_first_main_after_mulligan(opening, PlayerId::P0, human);
        }
    }

    fn assert_first_main_after_mulligan(
        mut opening: HumanOpeningV1,
        starting: PlayerId,
        human: PlayerId,
    ) {
        opening.mulligan().unwrap();
        opening.keep().unwrap();
        opening.bottom(&[0]).unwrap();
        let mut session = opening.into_session().unwrap();
        assert!(session.state.engine.event_log.is_empty());
        assert_eq!(session.state.players[0].draws_this_turn, 0);
        assert_eq!(session.state.players[1].draws_this_turn, 0);
        for target in [starting, starting.opponent()] {
            let mut reached = false;
            for _ in 0..128 {
                if session.state.active_player == target
                    && session.state.step == crate::state::Step::Main1
                {
                    reached = true;
                    break;
                }
                let FastActorResponseV1::Decision(decision) = session.current_response() else {
                    panic!("unexpected terminal before first main");
                };
                let selected = session
                    .current
                    .as_ref()
                    .unwrap()
                    .candidates
                    .iter()
                    .position(|candidate| {
                        matches!(&candidate.semantic, ActionSemanticV1::Pass { .. })
                    })
                    .expect("all-land fixture offers pass");
                session
                    .step(decision.episode_id, decision.step, selected as u32)
                    .unwrap();
            }
            assert!(reached, "first main must be reachable with pass actions");
            let kept = if target == human { 6 } else { 7 };
            assert_eq!(
                session.state.players[target.index()].hand.len(),
                kept + usize::from(target != starting)
            );
            assert_eq!(
                session.state.players[target.index()].draws_this_turn,
                u32::from(target != starting)
            );
            assert_eq!(
                session.state.players[target.opponent().index()].draws_this_turn,
                0
            );
        }
    }
}
