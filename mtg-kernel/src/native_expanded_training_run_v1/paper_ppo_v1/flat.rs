//! FlatV4 with the standard state and action digests, reusing buffers across games.
//! Adapted from WillWroble/mtg-kernel 440881b7c, xmage_graph_v1.rs (MIT).

#[derive(Default)]
pub(super) struct FlatEncoder {
    encoder: crate::flat_policy_v4::FlatDecisionEncoderV4,
    objects: Vec<crate::flat_policy_v2::FlatObjectCoreV2>,
    relations: Vec<crate::flat_policy_v2::FlatRelationV2>,
    object_subtypes: Vec<crate::flat_policy_v2::FlatObjectSubtypeV2>,
    ability_uses: Vec<crate::flat_policy_v2::FlatObjectAbilityUseV2>,
    goads: Vec<crate::flat_policy_v2::FlatObjectGoadV2>,
    completed_dungeons: Vec<crate::flat_policy_v2::FlatCompletedDungeonV2>,
    effect_subtype_changes: Vec<crate::flat_policy_v2::FlatEffectSubtypeChangeV2>,
    context_path_elements: Vec<crate::flat_policy_v2::FlatContextPathElementV2>,
    actions: Vec<crate::flat_policy_v2::FlatScorerActionCoreV2>,
    action_refs: Vec<crate::flat_policy_v2::FlatScorerActionRefV2>,
    tensorizer: crate::native_flat_tensorizer_v4::NativeFlatTensorizerV4,
    tensor: crate::native_flat_tensorizer_v4::NativeFlatDecisionTensorV4,
}

impl FlatEncoder {
    pub(super) fn encode(
        &mut self,
        session: &crate::rl_session::FastActorSessionV1,
    ) -> Result<crate::native_policy_value_net_v1::NativeEncodedDecisionViewV1<'_>, String> {
        let crate::rl_session::FastActorResponseV1::Decision(expected) = session.current_response()
        else {
            return Err("no current decision".into());
        };
        let decision = session
            .encode_current_flat_scoring_decision_owned_v4(
                expected,
                &mut self.encoder,
                &mut crate::flat_policy_v2::FlatScoringOwnedBuffersV2 {
                    objects: &mut self.objects,
                    relations: &mut self.relations,
                    object_subtypes: &mut self.object_subtypes,
                    ability_uses: &mut self.ability_uses,
                    goads: &mut self.goads,
                    completed_dungeons: &mut self.completed_dungeons,
                    effect_subtype_changes: &mut self.effect_subtype_changes,
                    context_path_elements: &mut self.context_path_elements,
                    actions: &mut self.actions,
                    action_refs: &mut self.action_refs,
                },
            )
            .map_err(|e| format!("{e:?}"))?;
        let view = crate::flat_policy_v4::FlatScoringDecisionViewV4::new(
            crate::flat_policy_v2::FlatScoringDecisionViewV2::new(
                &decision.globals,
                &self.objects,
                &self.relations,
                &self.object_subtypes,
                &self.ability_uses,
                &self.goads,
                &self.completed_dungeons,
                &self.effect_subtype_changes,
                &self.context_path_elements,
                &self.actions,
                &self.action_refs,
            ),
            &decision.extensions,
        );
        self.tensorizer
            .fill(view, &mut self.tensor)
            .map_err(|e| format!("{e:?}"))?;
        Ok(crate::native_flat_tensorizer_v4::encoded_decision_view_v4(
            &self.tensor,
        ))
    }
}
