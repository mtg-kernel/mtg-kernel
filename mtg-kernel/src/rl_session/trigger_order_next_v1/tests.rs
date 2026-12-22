//! #1036: a large simultaneous trigger group in a `limited40-v1` flat session
//! is ordered one occurrence at a time; everything else keeps its bytes.
//!
//! The fixture uses only Limited (FDN) cards, so it runs in the limited-only
//! builds. One batch holds two classes in one APNAP group, the shape of the
//! census stops: a Beast-Kin Ranger trigger per Faerie token entering
//! (identical triggers of one source) and a Homunculus Horde trigger per
//! Horde on its controller's second draw (one effect, distinct sources).

use super::*;
use crate::card_def::card_id_by_name;
use crate::event::{propose_and_commit, ProposedEvent};
use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
use crate::sideboard::DeckFormatV1;
use crate::state::{Counters, GameObject, GameState, ObjectStateV4, Step, Zone};

const CAP_TEXT_8: &str =
    "fail_closed:trigger order decision has 8 pending triggers, exceeding fail-closed cap 7";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModeV1 {
    V3,
    CubeV1,
}

fn put_on_battlefield(state: &mut GameState, player: PlayerId, name: &str) {
    let card_def = card_id_by_name(name).unwrap();
    let id = state.objects.push(GameObject {
        card_def,
        name: name.to_string(),
        owner: player,
        controller: player,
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
    state.players[player.index()].battlefield.push(id);
}

/// P0 controls Beast-Kin Ranger and `hordes` Homunculus Hordes; in one
/// batch P0 draws its second card (when `hordes > 0`) and creates `tokens`
/// Faerie tokens, so P0's group holds `hordes + tokens` triggers.
fn group_state(base: &GameState, hordes: usize, tokens: usize) -> GameState {
    let mut state = base.clone();
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.stack.clear();
    state.engine.pending_triggers.clear();
    state.engine.event_log.clear();
    put_on_battlefield(&mut state, PlayerId::P0, "Beast-Kin Ranger");
    for _ in 0..hordes {
        put_on_battlefield(&mut state, PlayerId::P0, "Homunculus Horde");
    }
    state.players[0].draws_this_turn = 0;
    batch(
        &mut state,
        if hordes > 0 { 2 } else { 0 },
        tokens,
        hordes + tokens,
    );
    state
}

/// One simultaneous batch: P0 draws `draws` cards and creates `tokens`
/// Faerie tokens; the P0 group it triggers (`expected` occurrences) joins
/// the pending triggers.
fn batch(state: &mut GameState, draws: usize, tokens: usize, expected: usize) {
    for _ in 0..draws {
        propose_and_commit(state, ProposedEvent::draw(PlayerId::P0));
    }
    let token = card_id_by_name("Faerie Token").unwrap();
    for _ in 0..tokens {
        propose_and_commit(state, ProposedEvent::create_token(token, PlayerId::P0));
    }
    let triggers = crate::trigger::collect_and_process(state);
    assert_eq!(triggers.len(), expected);
    assert!(triggers.iter().all(|t| t.controller == PlayerId::P0));
    state.engine.pending_triggers.extend(triggers);
}

fn deck(cards: usize) -> Vec<u16> {
    vec![card_id_by_name("Swamp").unwrap(); cards]
}

/// A fast session at the group. `format` is the decks' size rule (40 cards
/// for `limited40-v1`, 60 otherwise), so the gate is set exactly as the
/// real constructors set it.
fn fast_at_group(
    mode: ModeV1,
    format: Option<DeckFormatV1>,
    hordes: usize,
    tokens: usize,
    max_policy_steps: u64,
) -> FastActorSessionV1 {
    let cards = if format.is_some() { 40 } else { 60 };
    let ids = ["custom-test-p0".to_string(), "custom-test-p1".to_string()];
    let windows = [SeatPriorityWindowsV1::HarnessV2; 2];
    let mut session = match mode {
        ModeV1::V3 => FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_windows_and_deck_format_v1(
            7, 123, 8192, max_policy_steps, ids, [deck(cards), deck(cards)], PlayerId::P0, windows, format,
        ),
        ModeV1::CubeV1 => FastActorSessionV1::reset_cube_flat_action_v1(
            7, 123, 8192, max_policy_steps, ids, [deck(cards), deck(cards)], PlayerId::P0, windows, format,
            false,
        ),
    }
    .unwrap();
    let board_tokens = if tokens == 256 { 8 } else { tokens };
    session.state = group_state(&session.state, hordes, board_tokens);
    if tokens == 256 {
        // Keep the projected board small while exercising the engine-sized menu.
        let base = session.state.engine.pending_triggers.clone();
        session.state.engine.pending_triggers = (0..32).flat_map(|_| base.clone()).collect();
    }
    open_group(&mut session, format);
    session
}

fn open_group(session: &mut FastActorSessionV1, format: Option<DeckFormatV1>) {
    let mut surface = PolicySurfaceV5::new_for_session();
    if trigger_order_next_gate_v1(format) {
        surface.set_limited40_trigger_order_next_v1();
    }
    session.surface = surface;
    session.environment_revision = 0;
    session.policy_step_count = 0;
    session.physical_decision_count = 0;
    session.current = None;
    session.terminal = None;
    session.advance_to_decision_or_terminal();
}

fn decision(session: &FastActorSessionV1) -> FastActorDecisionV1 {
    match session.current_response() {
        FastActorResponseV1::Decision(decision) => decision,
        FastActorResponseV1::Terminal(terminal) => panic!("terminal: {}", terminal.terminal_reason),
    }
}

fn candidates(session: &FastActorSessionV1) -> &[CorePolicyActionCandidateV1] {
    &session.current.as_ref().unwrap().candidates
}

/// Picks the occurrence `trigger_index` of the open group.
fn pick(session: &mut FastActorSessionV1, trigger_index: usize) {
    let d = decision(session);
    let selected = candidates(session)
        .iter()
        .position(|c| {
            matches!(c.semantic, ActionSemanticV1::ChooseTriggerOrderNext {
                trigger_index: index, .. } if index == trigger_index)
        })
        .expect("occurrence offered");
    session
        .step(d.episode_id, d.step, u32::try_from(selected).unwrap())
        .unwrap();
}

fn stack_effects(state: &GameState) -> Vec<crate::effect::EffectOp> {
    state
        .stack
        .iter()
        .map(|item| item.inline_effect.clone().unwrap())
        .collect()
}

#[test]
fn gate_is_limited40_only() {
    assert!(trigger_order_next_gate_v1(Some(DeckFormatV1::Limited40V1)));
    assert!(!trigger_order_next_gate_v1(None));
}

#[test]
fn seven_keeps_the_single_permutation_menu() {
    let session = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 3, 16384);
    let d = decision(&session);
    assert_eq!((d.substep_index, d.substep_count), (0, 1));
    assert!(!session.surface.has_hunter_order_v45());
    let menu = candidates(&session);
    assert_eq!(menu.len(), 5040);
    assert!(menu
        .iter()
        .all(|c| matches!(c.semantic, ActionSemanticV1::OrderTriggers { .. })));
}

fn assert_orders_one_at_a_time(mode: ModeV1, hordes: usize, tokens: usize, order: &[usize]) {
    let mut session = fast_at_group(mode, Some(DeckFormatV1::Limited40V1), hordes, tokens, 16384);
    let n = hordes + tokens;
    assert_eq!(order.len(), n);
    let before = session.state.clone();
    let pending = before.engine.pending_triggers.clone();
    let first = decision(&session);
    for (k, &index) in order.iter().enumerate() {
        let d = decision(&session);
        assert_eq!((d.substep_index, d.substep_count), (k as u32, n as u32));
        assert_eq!(d.physical_decision_id, first.physical_decision_id);
        assert_eq!(d.step, first.step + k as u64);
        // The remaining occurrences, in pending order, each bound to the
        // exact prefix chosen so far.
        let offered: Vec<usize> = candidates(&session)
            .iter()
            .map(|c| match &c.semantic {
                ActionSemanticV1::ChooseTriggerOrderNext {
                    trigger_index,
                    ordered_prefix,
                    pending_count,
                    ..
                } => {
                    assert_eq!(ordered_prefix.as_slice(), &order[..k]);
                    assert_eq!(*pending_count, n);
                    *trigger_index
                }
                other => panic!("unexpected row {other:?}"),
            })
            .collect();
        let expected: Vec<usize> = (0..n).filter(|i| !order[..k].contains(i)).collect();
        assert_eq!(offered, expected);
        if k + 1 == n {
            // The last pick is the one complete permutation; placed on a
            // probe it stacks the group in the chosen order, bottom first.
            let last = candidates(&session)
                .iter()
                .find(|c| {
                    matches!(c.semantic, ActionSemanticV1::ChooseTriggerOrderNext {
                    trigger_index: i, .. } if i == index)
                })
                .unwrap()
                .policy_action
                .clone();
            assert_eq!(
                last,
                PolicyActionV5::Surface(crate::surface::SurfaceAction::Action(
                    crate::engine::Action::OrderTriggers(order.to_vec())
                ))
            );
            let mut surface = session.surface.clone();
            let mut probe = session.state.clone();
            let revision = session.environment_revision;
            surface
                .apply_owned(&mut probe, last, revision, revision + 1)
                .unwrap();
            let stacked: Vec<_> = order.iter().map(|&i| pending[i].effect.clone()).collect();
            assert_eq!(stack_effects(&probe), stacked);
            assert!(probe.engine.pending_triggers.is_empty());
        }
        pick(&mut session, index);
        if k + 1 < n {
            // No engine action while the prefix is open.
            assert_eq!(session.state, before);
            assert_eq!(session.physical_decision_count(), 0);
        }
    }
    assert_eq!(session.policy_step_count(), n as u64);
    assert_eq!(session.physical_decision_count(), 1);
    assert!(!session.surface.has_hunter_order_v45());
    assert!(session.state.engine.pending_triggers.is_empty());
}

#[test]
fn eight_mixed_classes_order_one_at_a_time_and_commit_once() {
    assert_orders_one_at_a_time(ModeV1::V3, 4, 4, &[5, 0, 7, 1, 4, 2, 6, 3]);
}

#[test]
fn eight_mixed_classes_cube_v1_order_one_at_a_time() {
    assert_orders_one_at_a_time(ModeV1::CubeV1, 4, 4, &[7, 6, 5, 4, 3, 2, 1, 0]);
}

#[test]
fn identical_triggers_keep_distinct_occurrences() {
    // Eight identical Ranger triggers of one source: every occurrence stays
    // its own choice.
    assert_orders_one_at_a_time(ModeV1::V3, 0, 8, &[3, 1, 4, 0, 5, 7, 2, 6]);
}

#[test]
fn fourteen_like_the_census_orders_every_occurrence() {
    let order: Vec<usize> = (0..14).rev().collect();
    assert_orders_one_at_a_time(ModeV1::V3, 7, 7, &order);
}

#[test]
fn the_reopened_surface_opt_in_closes_with_the_group() {
    let mut session = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 4, 16384);
    assert!(session.surface.has_hunter_order_v45());
    assert!(session.surface.hunter_order_enabled_for_test_v45());
    for index in 0..8 {
        pick(&mut session, index);
    }
    // The opt-in lasts exactly as long as the group.
    assert!(!session.surface.has_hunter_order_v45());
    assert!(!session.surface.hunter_order_enabled_for_test_v45());
    // A later large group opens again from the closed surface.
    session.state.stack.clear();
    batch(&mut session.state, 0, 8, 8);
    session.current = None;
    session.advance_to_decision_or_terminal();
    assert!(session.surface.has_hunter_order_v45());
    let d = decision(&session);
    assert_eq!((d.substep_index, d.substep_count), (0, 8));
    assert_eq!(d.physical_decision_id, 1);
}

#[test]
fn stale_or_out_of_range_answers_do_not_mutate() {
    let mut session = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 4, 16384);
    let old = decision(&session);
    pick(&mut session, 6);
    let before = session.current_response();
    let state = session.state.clone();
    // The superseded step and an index past the shrunk menu are refused.
    assert_eq!(
        session.step(old.episode_id, old.step, 0).unwrap_err().code,
        RlSessionErrorCode::ExpectedStepMismatch
    );
    let d = decision(&session);
    assert_eq!(d.legal_action_count, 7);
    assert_eq!(
        session.step(d.episode_id, d.step, 7).unwrap_err().code,
        RlSessionErrorCode::SelectedIndexOutOfRange
    );
    assert_eq!(session.current_response(), before);
    assert_eq!(session.state, state);
    // The surface refuses picks that do not extend its exact prefix.
    for stale in [vec![2], vec![2, 6], vec![6, 6], vec![6, 8]] {
        let action = PolicyActionV5::Surface(crate::surface::SurfaceAction::Action(
            crate::engine::Action::OrderTriggers(stale),
        ));
        let mut surface = session.surface.clone();
        let mut probe = session.state.clone();
        let revision = session.environment_revision;
        assert!(surface
            .apply_owned(&mut probe, action, revision, revision + 1)
            .is_err());
        assert_eq!(probe, session.state);
    }
    pick(&mut session, 2);
    match &candidates(&session)[0].semantic {
        ActionSemanticV1::ChooseTriggerOrderNext { ordered_prefix, .. } => {
            assert_eq!(ordered_prefix, &vec![6, 2]);
        }
        other => panic!("unexpected row {other:?}"),
    }
}

#[test]
fn staged_search_token_commits_to_prefix_order() {
    let a = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 4, 16384);
    let mut b = a.clone();
    let mut a = a;
    pick(&mut a, 5);
    pick(&mut a, 0);
    pick(&mut b, 0);
    pick(&mut b, 5);

    let d = decision(&a);
    assert_eq!(d, decision(&b));
    assert_eq!(a.state, b.state);
    let token = a.kernel_search_action_token_v4(d).unwrap();
    assert_ne!(token, b.kernel_search_action_token_v4(d).unwrap());
    assert!(b.kernel_search_consume_v4(d, token, 0).is_err());
    assert_eq!(d, decision(&b));
}

#[test]
fn the_native_scorer_accepts_a_group_of_256_occurrences() {
    let mut session = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 0, 256, 16384);
    let mut policy = crate::sideboard_play_policy_v1::FrozenPlayPolicyV1::training_fixture_v4()
        .into_flat_v7_transfer_v1()
        .unwrap()
        .fork_for_collection_v3()
        .unwrap();
    policy.reset_sampling_v1([5, 6]);

    session.enable_flat_v9_history_v1().unwrap();
    let parity_path = std::env::var_os("MTG_KERNEL_STAGED_TRIGGER_PARITY_OUT");
    let mut cases = Vec::new();
    for expected in [256, 255] {
        let d = decision(&session);
        assert_eq!(d.legal_action_count, expected);
        let ActionSemanticV1::ChooseTriggerOrderNext {
            pending_count,
            ordered_prefix,
            ..
        } = &candidates(&session)[0].semantic
        else {
            panic!("expected a staged order row");
        };
        let remaining = pending_count - ordered_prefix.len();
        // The prior native row builder required this exact u8 conversion.
        assert_eq!(u8::try_from(remaining).is_err(), expected == 256);
        let (selected, scores, _) = policy.select_with_training_tensor_v4(&session).unwrap();
        assert_eq!(scores.logits.len(), expected as usize);
        let (_, tensor, pairing) = crate::flat_policy_v6::tests::v9_tensors_v1(&session).unwrap();
        assert_eq!(
            tensor.action_features.len(),
            expected as usize * crate::native_flat_tensorizer_v9::schema_v9().action_feature_dim
        );
        if parity_path.is_some() {
            cases.push(parity_case(&session, tensor, pairing));
        }
        session.step(d.episode_id, d.step, selected).unwrap();
    }
    assert_eq!(session.physical_decision_count(), 0);
    cases.extend(library_trigger_parity_cases(false));
    cases.extend(library_trigger_parity_cases(true));
    if let Some(path) = parity_path {
        std::fs::write(path, serde_json::to_vec(&cases).unwrap()).unwrap();
    }
}

fn library_trigger_parity_cases(known: bool) -> Vec<serde_json::Value> {
    let format = Some(DeckFormatV1::Limited40V1);
    let mut session = fast_at_group(ModeV1::CubeV1, format, 6, 2, 16384);
    let source = session
        .state
        .engine
        .pending_triggers
        .iter()
        .map(|trigger| trigger.source)
        .find(|&source| session.state.objects.get(source).name == "Beast-Kin Ranger")
        .expect("Beast-Kin Ranger triggers");
    let positions: Vec<_> = session
        .state
        .engine
        .pending_triggers
        .iter()
        .enumerate()
        .filter_map(|(position, trigger)| (trigger.source == source).then_some(position))
        .collect();
    assert_eq!(positions.len(), 2);
    session.state.players[0]
        .battlefield
        .retain(|&card| card != source);
    let card = session.state.objects.get_mut(source);
    card.zone = Zone::Library;
    card.zone_change_count += 1;
    let library = &mut session.state.players[0].library;
    let position = library.len();
    library.push(source);
    if known {
        session
            .state
            .reveal_library_position(PlayerId::P0, PlayerId::P0, position);
        session
            .state
            .reveal_library_position(PlayerId::P0, PlayerId::P0, 0);
    }
    open_group(&mut session, format);
    session.enable_flat_v9_history_v1().unwrap();
    let mut limited = limited_episode_at_group(session.state.clone());

    let visible = (0..8)
        .find(|position| !positions.contains(position))
        .unwrap();
    let mut cases = Vec::new();
    for expected in [8, 7] {
        assert_eq!(decision(&session).legal_action_count, expected);
        let (_, tensor, pairing) = crate::flat_policy_v6::tests::v9_tensors_v1(&session).unwrap();
        let source_nodes: Vec<_> = candidates(&session)
            .iter()
            .zip(&tensor.action_ref_node_indices)
            .filter_map(|(candidate, &node)| match candidate.semantic {
                ActionSemanticV1::ChooseTriggerOrderNext { trigger_index, .. }
                    if positions.contains(&trigger_index) =>
                {
                    Some(node)
                }
                _ => None,
            })
            .collect();
        assert_eq!(source_nodes.len(), 2);
        assert_eq!(source_nodes[0] == source_nodes[1], known);
        let case = parity_case(&session, tensor, pairing);
        let RlSessionResponseV1::Decision(json) = limited.current_response() else {
            panic!("Limited JSON session left the group");
        };
        // The Limited JSONL reply embeds this production decision verbatim.
        let limited_json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&json).unwrap()).unwrap();
        assert_eq!(case["legal_actions"], limited_json["legal_actions"]);
        for &position in &positions {
            assert!(
                case["observation"]["projection"]["engine_context"]["pending_triggers"][position]
                    ["source"]
                    .is_null()
            );
            let staged_source = case["legal_actions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["semantic"]["trigger_index"] == position)
                .unwrap()["semantic"]["source"]
                .clone();
            assert_eq!(
                limited_json["observation"]["projection"]["engine_context"]["pending_triggers"]
                    [position]["source"],
                staged_source,
            );
            assert_eq!(
                staged_source["zone"],
                if known { "Library" } else { "Battlefield" }
            );
        }
        cases.push(case);
        if expected == 8 {
            let action = json.legal_actions.iter().find(|row| {
                matches!(row.semantic, ActionSemanticV1::ChooseTriggerOrderNext { trigger_index, .. }
                    if trigger_index == visible)
            }).unwrap();
            limited
                .step(
                    json.episode_id,
                    json.step,
                    action.selected_index,
                    &action.stable_id,
                )
                .unwrap();
            pick(&mut session, visible);
        }
    }
    cases
}

fn parity_case(
    session: &FastActorSessionV1,
    tensor: crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2,
    pairing: Vec<i64>,
) -> serde_json::Value {
    let wire = session
        .flat_v9_staged_trigger_order_json_v1(decision(session))
        .unwrap();
    let mut case: serde_json::Value = serde_json::from_str(&wire).unwrap();
    case["tensor"] = serde_json::json!({
            "state": tensor.state,
            "object_features": tensor.object_features,
            "object_card_ids": tensor.object_card_ids,
            "object_groups": tensor.object_groups,
            "object_node_ids": tensor.object_node_ids,
            "edge_features": tensor.edge_features,
            "edge_source_indices": tensor.edge_source_indices,
            "edge_target_indices": tensor.edge_target_indices,
            "action_features": tensor.action_features,
            "action_ref_features": tensor.action_ref_features,
            "action_ref_card_ids": tensor.action_ref_card_ids,
            "action_ref_action_indices": tensor.action_ref_action_indices,
            "action_ref_node_indices": tensor.action_ref_node_indices,
            "pairing_node_indices": pairing,
    });
    case
}

#[test]
fn policy_step_cap_covers_the_whole_group() {
    // Eight picks fit exactly in eight steps.
    let exact = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 4, 8);
    assert_eq!(decision(&exact).substep_count, 8);
    // Seven cannot hold the group: the session truncates before any pick.
    let short = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 4, 7);
    let FastActorResponseV1::Terminal(terminal) = short.current_response() else {
        panic!("expected truncation");
    };
    assert_eq!(terminal.terminal_reason, "policy_step_cap_reached:7");
    assert_eq!(terminal.policy_step_count, 0);
}

#[test]
fn pauper_and_ungated_modes_keep_the_fail_closed_stop() {
    // 60-card (Pauper/default format) sessions stop exactly as today.
    let pauper = fast_at_group(ModeV1::V3, None, 4, 4, 16384);
    let FastActorResponseV1::Terminal(terminal) = pauper.current_response() else {
        panic!("expected the fail-closed stop");
    };
    assert_eq!(terminal.terminal_reason, CAP_TEXT_8);
    assert_eq!(terminal.policy_step_count, 0);
    assert_eq!(terminal.physical_decision_count, 0);
    assert!(!pauper.surface.has_hunter_order_v45());
    // A gated surface in an ungated contract mode (V2) stops the same way.
    let mut v2 = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 3, 4, 16384);
    v2.flat_action_contract_mode = FlatActionContractModeV1::V2;
    v2.current = None;
    v2.terminal = None;
    batch(&mut v2.state, 0, 1, 1);
    v2.advance_to_decision_or_terminal();
    let FastActorResponseV1::Terminal(terminal) = v2.current_response() else {
        panic!("expected the fail-closed stop");
    };
    assert_eq!(terminal.terminal_reason, CAP_TEXT_8);
    assert!(!v2.surface.has_hunter_order_v45());
}

#[test]
fn the_flat_v7_row_reuses_order_triggers_column() {
    use crate::rl_session::{FlatActionObjectV2, FlatActionRefV2};
    let mut session = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 4, 16384);
    pick(&mut session, 5);
    pick(&mut session, 0);
    let d = decision(&session);
    let mut actions = vec![FlatActionCoreV1::default(); 64];
    let mut refs = vec![FlatActionRefV2::default(); 64];
    let mut objects = vec![FlatActionObjectV2::default(); 64];
    let slice = session
        .encode_current_flat_action_slice_v4(
            d,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut actions,
                refs: &mut refs,
                objects: &mut objects,
            },
        )
        .unwrap();
    assert_eq!(slice.active_action_count, 6);
    assert_eq!(slice.active_ref_count, 6);
    for (row, index) in [1usize, 2, 3, 4, 6, 7].into_iter().enumerate() {
        let core = actions[row];
        assert_eq!(core.kind, FlatActionKindV1::OrderTriggers);
        assert_eq!(usize::from(core.option_index), index);
        assert_eq!(core.option_count, 8);
        assert_eq!(core.selected_count, 2);
        assert_eq!(core.remaining, 6);
        assert_eq!(core.ref_len, 1);
        let reference = refs[usize::try_from(core.ref_start).unwrap()];
        assert_eq!(reference.role, FlatActionRefRoleV1::PendingSources);
        assert_eq!(usize::from(reference.order_index), index);
        assert_eq!(reference.associated_order, 2);
    }
}

#[test]
fn flat_v7_scores_every_pick_and_keeps_its_contract_digest() {
    let base = crate::sideboard_play_policy_v1::FrozenPlayPolicyV1::training_fixture_v4()
        .into_flat_v7_transfer_v1()
        .unwrap();
    // The digest the T2 census (baseline 37b70085f) recorded.
    assert_eq!(
        base.feature_identity_v1().feature_contract_digest,
        "1f894f0dcaaeb4e5ac0233e3f39d866c0dddca494f1afc8152107bded0551a4d"
    );
    let mut policy = base.fork_for_collection_v3().unwrap();
    policy.reset_sampling_v1([5, 6]);
    let mut session = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 7, 7, 16384);
    for k in 0..14 {
        let d = decision(&session);
        assert_eq!(d.substep_index, k);
        let (selected, scores, _) = policy.select_with_training_tensor_v4(&session).unwrap();
        assert_eq!(scores.logits.len(), 14 - k as usize);
        session.step(d.episode_id, d.step, selected).unwrap();
    }
    assert_eq!(session.physical_decision_count(), 1);
    assert!(session.state.engine.pending_triggers.is_empty());
}

/// The JSON Limited session (`limited_trigger_order_candidates_v1`) and the
/// fast session offer the same rows, steps, actor and physical id at every
/// pick of the same group.
#[test]
fn json_limited_and_fast_sessions_agree_on_every_pick() {
    let mut fast = fast_at_group(ModeV1::V3, Some(DeckFormatV1::Limited40V1), 4, 4, 16384);
    let mut json = limited_episode_at_group(fast.state.clone());
    for index in [3usize, 7, 0, 5, 1, 6, 2, 4] {
        let RlSessionResponseV1::Decision(j) = json.current_response() else {
            panic!("JSON session left the group");
        };
        let f = decision(&fast);
        assert_eq!(j.step, f.step);
        assert_eq!(j.physical_decision_id, f.physical_decision_id);
        assert_eq!(j.acting_player, f.acting_player);
        let json_rows: Vec<_> = j.legal_actions.iter().map(|a| a.semantic.clone()).collect();
        let fast_rows: Vec<_> = candidates(&fast)
            .iter()
            .map(|c| c.semantic.clone())
            .collect();
        assert_eq!(json_rows, fast_rows);
        let action = j
            .legal_actions
            .iter()
            .find(|a| {
                matches!(a.semantic, ActionSemanticV1::ChooseTriggerOrderNext {
                    trigger_index: i, .. } if i == index)
            })
            .unwrap();
        json.step(
            j.episode_id,
            j.step,
            action.selected_index,
            &action.stable_id,
        )
        .unwrap();
        pick(&mut fast, index);
    }
    assert_eq!(json.policy_step_count(), fast.policy_step_count());
    assert_eq!(
        json.physical_decision_count(),
        fast.physical_decision_count()
    );
}

fn limited_episode_at_group(state: GameState) -> RlEpisodeSessionV1 {
    let swamp = card_id_by_name("Swamp").unwrap();
    let mut json = RlEpisodeSessionV1::reset_with_custom_decks_v1(
        7,
        123,
        8192,
        16384,
        ["custom-test-p0".into(), "custom-test-p1".into()],
        [&[swamp; 40], &[swamp; 40]],
        crate::surface_v2::PriorityModeV1::EngineWindowsV1,
        true,
    )
    .unwrap();
    json.state = state;
    json.surface = PolicySurfaceV5::new_with_priority_mode_v1(
        crate::surface_v2::PriorityModeV1::EngineWindowsV1,
        SuppressionAuditMode::Off,
    );
    json.environment_revision = 0;
    json.policy_step_count = 0;
    json.physical_decision_count = 0;
    json.current = None;
    json.terminal = None;
    json.advance_to_decision_or_terminal();
    json
}
