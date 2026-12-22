//! Exercise each scoring encoder on its own action contract. Frozen
//! encoders can refuse. No encoder may publish partial tables or panic.
use super::*;
use crate::{
    flat_policy_v1::{FlatDecisionErrorV1, FlatScoringOwnedBuffersV1},
    flat_policy_v2::{FlatDecisionErrorV2, FlatScoringOwnedBuffersV2},
    rl::ActionSemanticV1,
    rl_session::{FastActorResponseV1, FastActorSessionV1 as Session},
};

pub(super) fn check(s: &GameState) {
    let copy = s.stack.last().unwrap();
    assert!(copy.is_copy);
    let sacrifice = s.engine.pending_optional_cost_sacrifice.is_some();
    macro_rules! check_encoder {
        ($game:expr, $buffers:ident, $error:ident, $encode:ident $(, $inner:ident)?) => {{
            let game = &$game;
            let FastActorResponseV1::Decision(d) = game.current_response() else {
                panic!("expected the copy's decision: {:?}", game.current_response());
            };
            assert_eq!(d.acting_player as usize, copy.controller.index());
            assert_eq!(game.game_state().stack.last(), Some(copy));
            let menu = game.diagnostic_current_action_semantics().unwrap();
            assert_eq!(menu.len(), 2);
            if sacrifice {
                assert!(menu.iter().all(|action| matches!(action,
                    ActionSemanticV1::ChooseCostTarget { source, .. } if source.arena_id == copy.source.0
                )));
            } else {
                assert!(menu.iter().all(|action| matches!(action, ActionSemanticV1::ChooseOptionalCostUse { .. })));
            }
            let mut rows = $buffers {
                objects: &mut Vec::new(),
                relations: &mut Vec::new(),
                object_subtypes: &mut Vec::new(),
                ability_uses: &mut Vec::new(),
                goads: &mut Vec::new(),
                completed_dungeons: &mut Vec::new(),
                effect_subtype_changes: &mut Vec::new(),
                context_path_elements: &mut Vec::new(),
                actions: &mut Vec::new(),
                action_refs: &mut Vec::new(),
            };
            let encoded: Result<_, $error> = game.$encode(d, &mut Default::default(), &mut rows);
            match encoded {
                Ok(decision) => {
                    let engine = decision$(.$inner)?.globals.engine;
                    assert_eq!(rows.actions.len(), d.legal_action_count as usize);
                    assert_eq!(engine.pending_optional_cost.is_some(), !sacrifice);
                    assert_eq!(engine.pending_optional_sacrifice.is_some(), sacrifice);
                    if let Some(cost) = engine.pending_optional_cost {
                        assert!(cost.source_present && cost.spell_resume_source_present);
                        assert_eq!(cost.spell_resume_zone, None);
                    }
                    if let Some(cost) = engine.pending_optional_sacrifice {
                        assert!(cost.source_present && cost.spell_resume_source_present);
                        assert_eq!(cost.spell_resume_zone, None);
                    }
                }
                Err(error) => {
                    assert!(rows.objects.is_empty() && rows.actions.is_empty()
                        && rows.relations.is_empty() && rows.action_refs.is_empty(),
                        "{} left partial output after {error:?}", stringify!($encode));
                }
            }
        }};
    }
    let template = Session::reset_with_limits(23, 91, 128, 1024);
    check_encoder!(
        Session::import_infoset_with_surface_v1(&template, s.clone(), 0, None),
        FlatScoringOwnedBuffersV1,
        FlatDecisionErrorV1,
        encode_current_flat_scoring_decision_owned_v1
    );
    check_encoder!(
        Session::from_v2_fixture_state(s.clone()),
        FlatScoringOwnedBuffersV2,
        FlatDecisionErrorV2,
        encode_current_flat_scoring_decision_owned_v2
    );
    let v3 = Session::from_v3_fixture_state(s.clone());
    check_encoder!(
        v3,
        FlatScoringOwnedBuffersV2,
        FlatDecisionErrorV2,
        encode_current_flat_scoring_decision_owned_v3
    );
    check_encoder!(
        v3,
        FlatScoringOwnedBuffersV2,
        FlatDecisionErrorV2,
        encode_current_flat_scoring_decision_owned_v4
    );
    check_encoder!(
        Session::from_v5_fixture_state(s.clone()),
        FlatScoringOwnedBuffersV2,
        FlatDecisionErrorV2,
        encode_current_flat_scoring_decision_owned_v5
    );
    check_encoder!(
        Session::from_cube_v1_engine_windows_fixture_state(s.clone()),
        FlatScoringOwnedBuffersV2,
        FlatDecisionErrorV2,
        encode_current_flat_scoring_decision_owned_v9,
        v4
    );
}
