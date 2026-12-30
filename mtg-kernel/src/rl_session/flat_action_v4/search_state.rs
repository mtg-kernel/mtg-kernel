//! Additive V4 hidden-state clone. No playing route or legacy guard changes.
use super::*;
use crate::state::GameState;
#[cfg(test)]
mod chance_tests;
mod effect_refs;
mod key_step;
pub(crate) use key_step::V4SearchActionTokenV1;
#[cfg(test)]
pub(super) mod library_tests;
mod sampler;
pub(crate) use sampler::SlotFilterV1;
pub(super) fn redeterminize_call_v62(
    state: &mut GameState,
    actor: PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_call_v62(state, actor, seed)
}
pub(super) fn same_current_unknown_pool_v69(
    before: &crate::state::GameState,
    current: &crate::state::GameState,
    actor: crate::ids::PlayerId,
) -> bool {
    sampler::same_current_unknown_pool_v69(before, current, actor)
}
pub(super) fn redeterminize_muldrotha_v71(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_muldrotha_v71(state, actor, seed)
}
pub(super) fn redeterminize_tinybones_v72(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_tinybones_v72(state, actor, seed)
}
pub(super) fn redeterminize_liliana_v73(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_liliana_v73(state, actor, seed)
}
pub(super) fn redeterminize_kaito_v75(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_kaito_v75(state, actor, seed)
}
pub(super) fn redeterminize_chandra_v74(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_chandra_v74(state, actor, seed)
}
pub(super) fn redeterminize_genesis_wave_v69(
    state: &mut GameState,
    actor: PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_genesis_wave_v69(state, actor, seed)
}
/// Typed native-only successor entry; old V4 playing/search modes remain frozen.
pub(super) fn redeterminize_end_turn_v68(
    state: &mut GameState,
    actor: PlayerId,
    seed: u64,
) -> Result<(), V4SearchStateErrorV1> {
    sampler::redeterminize_end_turn_v68(state, actor, seed)
}

#[cfg(test)]
mod sampler_tests;
// This captured Throne root belongs to the original default Pauper catalog.
// Limited, Standard and Eternal all enable limited-fdn-fixtures.
#[cfg(all(test, not(feature = "limited-fdn-fixtures")))]
mod throne_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub(crate) enum V4SearchStateErrorV1 {
    UnsupportedActionContract,
    UnsupportedPhasing,
    UnsupportedStagedEscape,
    NoLiveDecision,
    DecisionLocalLibrary,
    InvalidVisibleBinding,
    HiddenStateContract,
    HiddenReferenceConflict,
    SampleCandidateRebuildFailed,
    SampleBoundaryEncodingFailed,
    SampleBoundaryChanged,
    LibraryChoicePlanFailed,
    LibraryChoiceRebuildFailed,
    LibraryChoiceOriginFailed,
    /// A caller's post-sample hook (e.g. a public deck prior) declared the
    /// sample incompatible. Like every sampler error, never retry the seed.
    SampleHookRejected,
    StepFailed,
    HaltedSimulation,
}
use V4SearchStateErrorV1 as Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V4SearchSampleMode {
    Legacy,
    #[cfg_attr(
        not(any(test, feature = "experimental-burn-net8-packed-cuda-v1")),
        allow(dead_code, reason = "constructed by opt-in search callers")
    )]
    LibraryChoiceV2,
    FutureChanceV3,
}

/// Why a resampled world's actor boundary failed to encode: the encoder
/// stage and its own error. Recording only (mtg-kernel#380); the sampler's
/// decision still reads only `V4SearchStateErrorV1::SampleBoundaryEncodingFailed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V4BoundaryEncodingFailureV1 {
    /// Bounded kind: `<stage>:<inner error variant>`.
    pub(crate) kind: String,
    /// Short description of the failing state (inner error with its payload,
    /// decision shape and the first live candidate that differs from the root's).
    pub(crate) detail: String,
}

/// Char-bounded copy of a diagnostic string.
fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// Variant name of an error's `Debug` form, without payload fields.
fn variant_name(debug: &str) -> String {
    let end = debug.find([' ', '{']).unwrap_or(debug.len());
    clip(debug[..end].trim_end(), 80)
}

/// `boundary`'s failure: the error the sampler acts on, plus the stage and
/// the inner encoder error that the mapping used to discard.
#[derive(Debug)]
struct BoundaryFailure {
    error: Error,
    stage: &'static str,
    inner: String,
}

impl BoundaryFailure {
    fn at(stage: &'static str, error: Error) -> impl FnOnce(String) -> Self {
        move |inner| Self {
            error,
            stage,
            inner,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Boundary {
    visible: Vec<u8>,
    scoring: crate::flat_policy_v4::FlatDecisionV4,
    slice: FlatActionDecisionSliceV3,
    actions: Vec<FlatActionCoreV1>,
    refs: Vec<FlatActionRefV2>,
    objects: Vec<FlatActionObjectV2>,
}

/// Reusable scratch buffers for encoding and comparing resampled search
/// boundaries across many simulations of one search.
#[derive(Default)]
pub(crate) struct V4BoundaryScratchV1 {
    visible: Vec<u8>,
    semantics: Vec<ActionSemanticV1>,
    encoder: crate::flat_policy_v4::FlatDecisionEncoderV4,
    scoring_objects: Vec<crate::flat_policy_v2::FlatObjectCoreV2>,
    relations: Vec<crate::flat_policy_v2::FlatRelationV2>,
    subtypes: Vec<crate::flat_policy_v2::FlatObjectSubtypeV2>,
    uses: Vec<crate::flat_policy_v2::FlatObjectAbilityUseV2>,
    goads: Vec<crate::flat_policy_v2::FlatObjectGoadV2>,
    dungeons: Vec<crate::flat_policy_v2::FlatCompletedDungeonV2>,
    changes: Vec<crate::flat_policy_v2::FlatEffectSubtypeChangeV2>,
    paths: Vec<crate::flat_policy_v2::FlatContextPathElementV2>,
    scoring_actions: Vec<crate::flat_policy_v2::FlatScorerActionCoreV2>,
    action_refs: Vec<crate::flat_policy_v2::FlatScorerActionRefV2>,
    actions: Vec<FlatActionCoreV1>,
    refs: Vec<FlatActionRefV2>,
    objects: Vec<FlatActionObjectV2>,
}

/// Precomputed root boundary and library-choice plan for an immutable search
/// root (`FastActorSessionV1`), shared across all simulations at that root.
pub(crate) struct PreparedV4SearchRootV1 {
    mode: V4SearchSampleMode,
    inner: Result<PreparedV4RootOkV1, Error>,
}

struct PreparedV4RootOkV1 {
    decision: FastActorDecisionV1,
    actor: PlayerId,
    before: Boundary,
    plan: Option<crate::effect::library_choice_search_v2::Plan>,
}

#[cfg(test)]
fn boundary(
    s: &FastActorSessionV1,
    d: FastActorDecisionV1,
    mode: V4SearchSampleMode,
) -> Result<Boundary, BoundaryFailure> {
    encode_boundary(s, d, mode, false)
}

/// `diagnose`: on a decision-input failure, also name the failing check
/// (recording only; costs a repeat of the checks, so only on request).
fn encode_boundary(
    s: &FastActorSessionV1,
    d: FastActorDecisionV1,
    mode: V4SearchSampleMode,
    diagnose: bool,
) -> Result<Boundary, BoundaryFailure> {
    let mut scratch = V4BoundaryScratchV1::default();
    let (scoring, slice) = encode_boundary_scratch(s, d, mode, diagnose, &mut scratch)?;
    Ok(Boundary {
        visible: scratch.visible,
        scoring,
        slice,
        actions: scratch.actions,
        refs: scratch.refs,
        objects: scratch.objects,
    })
}

fn encode_boundary_scratch(
    s: &FastActorSessionV1,
    d: FastActorDecisionV1,
    mode: V4SearchSampleMode,
    diagnose: bool,
    scratch: &mut V4BoundaryScratchV1,
) -> Result<
    (
        crate::flat_policy_v4::FlatDecisionV4,
        FlatActionDecisionSliceV3,
    ),
    BoundaryFailure,
> {
    if crate::eternal_e5a_v1::phasing::any(&s.state) {
        return Err(BoundaryFailure::at("scoring", Error::UnsupportedPhasing)(
            "UnsupportedPhasing".into(),
        ));
    }
    let invalid = |stage| BoundaryFailure::at(stage, Error::InvalidVisibleBinding);
    let (observation, raw_semantics) = s.diagnostic_current_decision_input_v4(d).map_err(|e| {
        invalid("decision_input")(if diagnose {
            // `<variant>@<check> <detail>`: the kind keeps variant and check.
            let check = s.diagnose_current_decision_input_v4(d);
            let (name, detail) = check.split_once(' ').unwrap_or((&check, ""));
            format!("{e:?}@{name} {detail}")
        } else {
            format!("{e:?}")
        })
    })?;
    if observation.extensions.pending_staged_escape_v1.is_some() {
        return Err(BoundaryFailure::at(
            "scoring",
            Error::UnsupportedStagedEscape,
        )("UnsupportedStagedEscape".into()));
    }
    if mode == V4SearchSampleMode::Legacy && observation.extensions.decision_local_library.is_some()
    {
        return Err(BoundaryFailure {
            error: Error::DecisionLocalLibrary,
            stage: "decision_local_library",
            inner: "DecisionLocalLibrary".into(),
        });
    }
    // Match the scorer's frozen-source semantics, not a relabeled hidden card.
    scratch.semantics.clear();
    scratch.semantics.extend(
        raw_semantics
            .into_iter()
            .map(|x| frozen_pending_trigger_semantic_v4(&s.state, x)),
    );
    scratch.visible.clear();
    serde_json::to_writer(&mut scratch.visible, &(&observation, &scratch.semantics))
        .map_err(|e| invalid("visible_json")(format!("Serialize {e}")))?;
    scratch.scoring_objects.clear();
    scratch.relations.clear();
    scratch.subtypes.clear();
    scratch.uses.clear();
    scratch.goads.clear();
    scratch.dungeons.clear();
    scratch.changes.clear();
    scratch.paths.clear();
    scratch.scoring_actions.clear();
    scratch.action_refs.clear();
    let scoring = s
        .encode_current_flat_scoring_decision_owned_v4(
            d,
            &mut scratch.encoder,
            &mut crate::flat_policy_v2::FlatScoringOwnedBuffersV2 {
                objects: &mut scratch.scoring_objects,
                relations: &mut scratch.relations,
                object_subtypes: &mut scratch.subtypes,
                ability_uses: &mut scratch.uses,
                goads: &mut scratch.goads,
                completed_dungeons: &mut scratch.dungeons,
                effect_subtype_changes: &mut scratch.changes,
                context_path_elements: &mut scratch.paths,
                actions: &mut scratch.scoring_actions,
                action_refs: &mut scratch.action_refs,
            },
        )
        .map_err(|e| invalid("scoring")(format!("{e:?}")))?;
    let count = d.legal_action_count as usize;
    let capacity = count
        .checked_mul(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1)
        .ok_or_else(|| invalid("capacity")("CheckedIntegerRange".into()))?
        .max(256);
    scratch.actions.clear();
    scratch.actions.resize(count, FlatActionCoreV1::default());
    scratch.refs.clear();
    scratch.refs.resize(capacity, FlatActionRefV2::default());
    scratch.objects.clear();
    scratch
        .objects
        .resize(capacity, FlatActionObjectV2::default());
    let slice = s
        .encode_current_flat_action_slice_v4(
            d,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut scratch.actions,
                refs: &mut scratch.refs,
                objects: &mut scratch.objects,
            },
        )
        .map_err(|e| invalid("action_slice")(format!("{e:?}")))?;
    scratch.actions.truncate(slice.active_action_count as usize);
    scratch.refs.truncate(slice.active_ref_count as usize);
    scratch.objects.truncate(slice.active_object_count as usize);
    Ok((scoring, slice))
}

impl Boundary {
    fn matches_scratch(
        &self,
        scoring: &crate::flat_policy_v4::FlatDecisionV4,
        slice: &FlatActionDecisionSliceV3,
        scratch: &V4BoundaryScratchV1,
    ) -> bool {
        self.visible == scratch.visible
            && self.scoring == *scoring
            && self.slice == *slice
            && self.actions == scratch.actions
            && self.refs == scratch.refs
            && self.objects == scratch.objects
    }
}

// Keep the origin-to-live-choice check separate so a stale stored origin can
// be tested against the same guard used by production redeterminization.
fn validate_library_origin_candidates_v4(
    state: &GameState,
    candidates: &[CorePolicyActionCandidateV1],
) -> Result<(), Error> {
    let Some(crate::effect::PendingEffectChoice::SelectTargets { legal, .. }) = state
        .engine
        .pending_effect
        .as_ref()
        .and_then(|p| p.choice.as_ref())
    else {
        return Err(Error::LibraryChoiceOriginFailed);
    };
    let expected: Vec<_> = legal.iter().map(|c| c.target).collect();
    let actual: Vec<_> = candidates
        .iter()
        .filter_map(|c| match &c.semantic {
            ActionSemanticV1::ChooseEffectTarget {
                target: crate::rl::TargetRefV1::Object { object },
                ..
            } => Some(crate::state::Target::Object(ObjectId(object.arena_id))),
            _ => None,
        })
        .collect();
    if actual != expected {
        return Err(Error::LibraryChoiceOriginFailed);
    }
    Ok(())
}

/// The future-chance stream `FutureChanceV3` installs for a sample `seed`:
/// the first eight bytes (little-endian) of
/// SHA256("mtg-kernel/v4-search-future-chance/v3\0" || seed LE).
pub(crate) fn future_chance_seed_v3(seed: u64) -> u64 {
    let mut hash = Sha256::new();
    hash.update(b"mtg-kernel/v4-search-future-chance/v3\0");
    hash.update(seed.to_le_bytes());
    let bytes = hash.finalize();
    u64::from_le_bytes(bytes[..8].try_into().expect("eight digest bytes"))
}

impl FastActorSessionV1 {
    /// SD1 (opt-in, never on a default path): a clone of this session whose
    /// hidden state is kept exactly as it is (no redeterminization) and whose
    /// future engine randomness is replaced by the stream `future` seeds
    /// (`resample_future_randomness_for_search_v3`). Nothing the actor
    /// observes changes, so the live decision and its candidates stay valid.
    pub(crate) fn kernel_clone_with_future_randomness_v1(&self, future: u64) -> Self {
        let mut copy = self.clone();
        copy.state.resample_future_randomness_for_search_v3(future);
        copy
    }

    #[cfg(test)]
    pub(crate) fn kernel_search_redeterminized_clone_v4(&self, seed: u64) -> Result<Self, Error> {
        self.search_clone_v4_inner(seed, |_, _| {})
    }
    pub(crate) fn kernel_search_redeterminized_clone_mode_v4(
        &self,
        seed: u64,
        mode: V4SearchSampleMode,
    ) -> Result<Self, Error> {
        self.search_clone_v4_mode_inner(seed, mode, |_, _| Ok(()), None, None)
    }
    /// `kernel_search_redeterminized_clone_mode_v4` with a fallible hook that
    /// edits the sampled hidden state after the whole-object shuffle and the
    /// fresh future chance, before the live candidates are rebuilt and the
    /// actor's boundary is compared. A hook that changes anything the actor
    /// observes therefore fails with `SampleBoundaryChanged`. When the
    /// sampled world's boundary fails to encode, `encoding_failure` receives
    /// the encoder stage and inner error (recording only; the returned error
    /// is still `SampleBoundaryEncodingFailed`).
    pub(crate) fn kernel_search_redeterminized_clone_hooked_v4(
        &self,
        seed: u64,
        mode: V4SearchSampleMode,
        hook: impl FnOnce(&mut GameState, PlayerId) -> Result<(), Error>,
        encoding_failure: &mut Option<V4BoundaryEncodingFailureV1>,
    ) -> Result<Self, Error> {
        self.search_clone_v4_mode_inner(seed, mode, hook, Some(encoding_failure), None)
    }
    /// SD1 (opt-in, diagnostic only): `kernel_search_redeterminized_clone_hooked_v4`
    /// in `FutureChanceV3` mode whose whole-object determinization permutes
    /// only the unknown slots `filter` keeps (`SlotFilterV1`).
    pub(crate) fn kernel_search_partial_clone_hooked_v1(
        &self,
        seed: u64,
        filter: SlotFilterV1,
        hook: impl FnOnce(&mut GameState, PlayerId) -> Result<(), Error>,
        encoding_failure: &mut Option<V4BoundaryEncodingFailureV1>,
    ) -> Result<Self, Error> {
        self.search_clone_v4_mode_inner(
            seed,
            V4SearchSampleMode::FutureChanceV3,
            hook,
            Some(encoding_failure),
            Some(filter),
        )
    }
    #[cfg(test)]
    pub(crate) fn kernel_search_redeterminized_clone_library_v2(
        &self,
        seed: u64,
    ) -> Result<Self, Error> {
        self.kernel_search_redeterminized_clone_mode_v4(seed, V4SearchSampleMode::LibraryChoiceV2)
    }
    #[cfg(test)]
    fn search_clone_v4_inner(
        &self,
        seed: u64,
        after_sample: impl FnOnce(&mut GameState, PlayerId),
    ) -> Result<Self, Error> {
        self.search_clone_v4_mode_inner(
            seed,
            V4SearchSampleMode::Legacy,
            |state, actor| {
                after_sample(state, actor);
                Ok(())
            },
            None,
            None,
        )
    }
    pub(crate) fn check_search_position_v4(&self) -> Result<(), Error> {
        if crate::eternal_e5a_v1::phasing::any(&self.state) {
            return Err(Error::UnsupportedPhasing);
        }
        if crate::rl::has_staged_escape_v1(&self.state) {
            return Err(Error::UnsupportedStagedEscape);
        }
        Ok(())
    }

    pub(crate) fn prepare_v4_search_root_v1(
        &self,
        mode: V4SearchSampleMode,
    ) -> PreparedV4SearchRootV1 {
        let inner = (|| -> Result<PreparedV4RootOkV1, Error> {
            self.check_search_position_v4()?;
            if self.flat_action_contract_mode != FlatActionContractModeV1::V3 {
                return Err(Error::UnsupportedActionContract);
            }
            let FastActorResponseV1::Decision(decision) = self.current_response() else {
                return Err(Error::NoLiveDecision);
            };
            let before = encode_boundary(self, decision, mode, false).map_err(|f| f.error)?;
            let actor = self.current.as_ref().ok_or(Error::NoLiveDecision)?.actor;
            let plan = if mode == V4SearchSampleMode::FutureChanceV3 {
                crate::effect::library_choice_search_v2::plan_future_v3(&self.state, actor)
                    .map_err(|_| Error::LibraryChoicePlanFailed)?
            } else if mode != V4SearchSampleMode::Legacy {
                crate::effect::library_choice_search_v2::plan(&self.state, actor)
                    .map_err(|_| Error::LibraryChoicePlanFailed)?
            } else {
                None
            };
            Ok(PreparedV4RootOkV1 {
                decision,
                actor,
                before,
                plan,
            })
        })();
        PreparedV4SearchRootV1 { mode, inner }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn kernel_search_redeterminized_clone_prepared_hooked_v4(
        &self,
        prepared: &PreparedV4SearchRootV1,
        scratch: &mut V4BoundaryScratchV1,
        seed: u64,
        hook: impl FnOnce(&mut GameState, PlayerId) -> Result<(), Error>,
        encoding_failure: &mut Option<V4BoundaryEncodingFailureV1>,
        partial: Option<SlotFilterV1>,
    ) -> Result<Self, Error> {
        let root = match &prepared.inner {
            Ok(ok) => ok,
            Err(error) => return Err(*error),
        };
        self.search_clone_v4_with_root_inner(
            seed,
            prepared.mode,
            root.decision,
            root.actor,
            &root.before,
            root.plan.as_ref(),
            scratch,
            hook,
            Some(encoding_failure),
            partial,
        )
    }

    fn search_clone_v4_mode_inner(
        &self,
        seed: u64,
        mode: V4SearchSampleMode,
        after_sample: impl FnOnce(&mut GameState, PlayerId) -> Result<(), Error>,
        encoding_failure: Option<&mut Option<V4BoundaryEncodingFailureV1>>,
        partial: Option<SlotFilterV1>,
    ) -> Result<Self, Error> {
        let prepared = self.prepare_v4_search_root_v1(mode);
        let root = match &prepared.inner {
            Ok(ok) => ok,
            Err(error) => return Err(*error),
        };
        let mut scratch = V4BoundaryScratchV1::default();
        self.search_clone_v4_with_root_inner(
            seed,
            mode,
            root.decision,
            root.actor,
            &root.before,
            root.plan.as_ref(),
            &mut scratch,
            after_sample,
            encoding_failure,
            partial,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn search_clone_v4_with_root_inner(
        &self,
        seed: u64,
        mode: V4SearchSampleMode,
        d: FastActorDecisionV1,
        actor: PlayerId,
        before: &Boundary,
        plan: Option<&crate::effect::library_choice_search_v2::Plan>,
        scratch: &mut V4BoundaryScratchV1,
        after_sample: impl FnOnce(&mut GameState, PlayerId) -> Result<(), Error>,
        encoding_failure: Option<&mut Option<V4BoundaryEncodingFailureV1>>,
        partial: Option<SlotFilterV1>,
    ) -> Result<Self, Error> {
        let original_candidates = &self
            .current
            .as_ref()
            .ok_or(Error::NoLiveDecision)?
            .candidates;
        let mut copy = self.clone();
        let sample = if let (V4SearchSampleMode::FutureChanceV3, Some(filter)) = (mode, partial) {
            sampler::redeterminize_partial_v1(&mut copy.state, actor, seed, plan, filter)
        } else if mode == V4SearchSampleMode::FutureChanceV3 {
            sampler::redeterminize_with_library_plan_classified(&mut copy.state, actor, seed, plan)
        } else {
            sampler::redeterminize_with_library_plan(&mut copy.state, actor, seed, plan)
        };
        if let Err(error) = sample {
            // Opt-in local correctness diagnostics only. Never overwrite a prior
            // root, expose this private state in a policy input, or resume play.
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(path) = std::env::var_os("MTG_V4_SEARCH_FAILURE_STATE") {
                use std::io::Write;
                if let Ok(mut file) = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                {
                    let record = serde_json::json!({"schema":"v4-search-failure-state/v1",
                        "actor":actor,"seed":seed,"error":error,"state":self.state});
                    if let Ok(bytes) = serde_json::to_vec(&record) {
                        let _ = file.write_all(&bytes).and_then(|_| file.sync_all());
                    }
                }
            }
            return Err(error);
        }
        if mode == V4SearchSampleMode::FutureChanceV3 {
            // `seed` already derives from visible root, experiment and
            // simulation ordinal. Separate future chance from hidden-pool RNG.
            copy.state
                .resample_future_randomness_for_search_v3(future_chance_seed_v3(seed));
        }
        after_sample(&mut copy.state, actor)?;
        if crate::eternal_e5a_v1::phasing::any(&copy.state) {
            return Err(Error::UnsupportedPhasing);
        }
        let mut current = copy.current.take().ok_or(Error::NoLiveDecision)?;
        if let Some(plan) = plan {
            plan.rebuild(&mut copy.state)
                .map_err(|_| Error::LibraryChoiceRebuildFailed)?;
            let pending = copy
                .state
                .engine
                .pending_effect
                .as_ref()
                .ok_or(Error::LibraryChoiceOriginFailed)?;
            let origin = crate::engine::pending_effect_targets_decision_v2(pending)
                .ok_or(Error::LibraryChoiceOriginFailed)?;
            current.origin_decision =
                PolicyDecisionV5::Surface(crate::surface_v2::SurfaceDecision::Decision(origin));
        }
        current.candidates =
            core_policy_action_candidates_v5(&current.origin_decision, &copy.state)
                .map_err(|_| Error::SampleCandidateRebuildFailed)?;
        if plan.is_some() {
            validate_library_origin_candidates_v4(&copy.state, &current.candidates)?;
        }
        current.flat_action_cache = None;
        current.flat_action_cache_error = None;
        current.flat_action_cache_v2 = None;
        current.flat_action_cache_error_v2 = None;
        // V3 normalization owns the live candidate ordering. Its cache may
        // reject hidden triggers; V4 intentionally derives its own fresh rows.
        let cache = super::super::flat_action_v3::prepare_and_build_v3(&copy, &mut current);
        flat_install_action_cache_build_result_v2(&mut current, cache);
        if plan.is_some() && current.candidates != *original_candidates {
            return Err(Error::SampleCandidateRebuildFailed);
        }
        copy.flat_action_cache_spare = None;
        copy.flat_action_cache_spare_v2 = None;
        copy.current = Some(current);
        let (after_scoring, after_slice) =
            match encode_boundary_scratch(&copy, d, mode, encoding_failure.is_some(), scratch) {
                Ok(after) => after,
                Err(failure)
                    if matches!(
                        failure.error,
                        Error::UnsupportedPhasing | Error::UnsupportedStagedEscape
                    ) =>
                {
                    return Err(failure.error)
                }
                Err(failure) => {
                    // Recording only (mtg-kernel#380): keep the inner error that
                    // the sampler's rejection kind does not carry.
                    #[cfg(not(target_arch = "wasm32"))]
                    let dump = std::env::var_os("MTG_V4_SEARCH_BOUNDARY_FAILURE_STATE");
                    #[cfg(target_arch = "wasm32")]
                    let dump = None::<std::ffi::OsString>;
                    if encoding_failure.is_some() || dump.is_some() {
                        let candidates =
                            &copy.current.as_ref().expect("installed above").candidates;
                        let failure = boundary_encoding_failure_v1(
                            &failure,
                            d,
                            original_candidates,
                            candidates,
                        );
                        #[cfg(not(target_arch = "wasm32"))]
                        if let Some(path) = dump {
                            write_boundary_failure_state_v1(
                                path, actor, seed, &failure, self, &copy,
                            );
                        }
                        if let Some(sink) = encoding_failure {
                            *sink = Some(failure);
                        }
                    }
                    return Err(Error::SampleBoundaryEncodingFailed);
                }
            };
        if !before.matches_scratch(&after_scoring, &after_slice, scratch) {
            return Err(Error::SampleBoundaryChanged);
        }
        Ok(copy)
    }
}

/// The recorded form of a resampled world's boundary encoding failure: the
/// stage and inner error variant as its kind, and a short detail naming the
/// decision and the first live candidate that differs from the root's.
fn boundary_encoding_failure_v1(
    failure: &BoundaryFailure,
    d: FastActorDecisionV1,
    original: &[CorePolicyActionCandidateV1],
    live: &[CorePolicyActionCandidateV1],
) -> V4BoundaryEncodingFailureV1 {
    let kind = format!("{}:{}", failure.stage, variant_name(&failure.inner));
    let differs = original
        .iter()
        .zip(live)
        .position(|(a, b)| a.semantic != b.semantic)
        .or_else(|| (original.len() != live.len()).then(|| original.len().min(live.len())));
    let candidate = match differs {
        None => "candidates unchanged".to_string(),
        Some(i) => format!(
            "first differing candidate {i}: root {:?} sampled {:?}",
            original.get(i).map(|c| &c.semantic),
            live.get(i).map(|c| &c.semantic)
        ),
    };
    let detail = format!(
        "{}; {:?} legal={} root_candidates={} sampled_candidates={}; {}",
        clip(&failure.inner, 400),
        d.decision_kind,
        d.legal_action_count,
        original.len(),
        live.len(),
        candidate
    );
    V4BoundaryEncodingFailureV1 {
        kind,
        detail: clip(&detail, 640),
    }
}

/// Opt-in local correctness diagnostics only (like
/// `MTG_V4_SEARCH_FAILURE_STATE`): the first boundary encoding failure's
/// root and sampled states. Never overwrites a file or resumes play.
#[cfg(not(target_arch = "wasm32"))]
fn write_boundary_failure_state_v1(
    path: std::ffi::OsString,
    actor: PlayerId,
    seed: u64,
    failure: &V4BoundaryEncodingFailureV1,
    root: &FastActorSessionV1,
    sampled: &FastActorSessionV1,
) {
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        let record = serde_json::json!({"schema":"v4-search-boundary-failure-state/v1",
            "actor":actor,"seed":seed,"kind":failure.kind,"detail":failure.detail,
            "root_state":root.state,"sampled_state":sampled.state});
        if let Ok(bytes) = serde_json::to_vec(&record) {
            let _ = file.write_all(&bytes).and_then(|_| file.sync_all());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_guided_search_core_v1::{
        ModelGuidedSearchLeafEvaluatorV1, ModelGuidedSearchLeafSiteV1,
    };
    use crate::policy_observation_v6::tests::{put, ready_state, ready_state_with_turn_authority};
    use crate::sideboard_play_policy_v1::FrozenPlayPolicyV1;
    pub(super) fn state(actor: PlayerId) -> GameState {
        let mut s = ready_state_with_turn_authority(actor);
        put(&mut s, actor, "Lightning Bolt", Zone::Hand);
        s.players[actor.index()].mana_pool[crate::mana::ManaColor::R.pool_index()] = 3;
        put(&mut s, actor.opponent(), "Gut Shot", Zone::Hand);
        put(&mut s, actor.opponent(), "Lotus Petal", Zone::Hand);
        for owner in [actor, actor.opponent()] {
            for name in ["Forest", "Mountain", "Island", "Swamp", "Counterspell"] {
                put(&mut s, owner, name, Zone::Library);
            }
        }
        s
    }
    pub(super) fn tensor_and_output(
        s: &FastActorSessionV1,
    ) -> (
        crate::phase1_bo3_learning_v1::Bo3CapturedTensorBitsV1,
        Vec<u32>,
        u32,
    ) {
        let mut p = FrozenPlayPolicyV1::training_fixture_v4();
        p.score_fast_session_v1(s).unwrap();
        let t = p.last_scored_training_tensor_v4().unwrap();
        let captured = crate::phase1_bo3_learning_v1::Bo3CapturedTensorBitsV1::from_tensor(
            &crate::native_flat_tensorizer_v3::NativeFlatDecisionTensorV3 {
                common: t.common.clone(),
            },
        );
        let FastActorResponseV1::Decision(d) = s.current_response() else {
            panic!("fixture")
        };
        let e = crate::sideboard_play_policy_v1::search_leaf_v4::V4SearchLeafEvaluatorV1::new(&p)
            .unwrap();
        let out = e
            .evaluate_leaf_v1(
                s,
                [0; 32],
                d.legal_action_count,
                ModelGuidedSearchLeafSiteV1::RootPrior,
            )
            .unwrap();
        (
            captured,
            out.legal_action_weights
                .iter()
                .map(|x| x.to_bits())
                .collect(),
            out.v_raw.to_bits(),
        )
    }
    fn multiset(s: &FastActorSessionV1, owner: PlayerId) -> Vec<u16> {
        let p = &s.state.players[owner.index()];
        let mut values: Vec<_> = p
            .hand
            .iter()
            .chain(&p.library)
            .map(|id| s.state.objects.get(*id).card_def)
            .collect();
        values.sort_unstable();
        values
    }
    #[test]
    fn v4_search_prediction_cache_follows_the_observers_library_knowledge() {
        use crate::inference_cache_v1::{CallOutcomeV1, InferenceCacheV1};

        for actor in [PlayerId::P0, PlayerId::P1] {
            let owner = actor.opponent();
            let mut a = state(actor);
            let mut b = a.clone();
            b.players[owner.index()].library.swap(0, 1);

            let cache = InferenceCacheV1::shared(8 << 20);
            let mut cached = FrozenPlayPolicyV1::training_fixture_v4();
            cached.attach_inference_cache_v1(&cache).unwrap();
            cached.set_inference_probe_v1(true).unwrap();
            let mut plain = FrozenPlayPolicyV1::training_fixture_v4();
            let mut score = |world: &GameState, expected: CallOutcomeV1| {
                let s = FastActorSessionV1::from_v3_fixture_state(world.clone());
                let actual = cached.score_fast_session_v1(&s).unwrap();
                let event = cached.take_inference_call_v1().unwrap().unwrap();
                assert_eq!(event.outcome, expected);
                let reference = plain.score_fast_session_v1(&s).unwrap();
                assert_eq!(actual.value.to_bits(), reference.value.to_bits());
                assert!(actual
                    .logits
                    .iter()
                    .map(|x| x.to_bits())
                    .eq(reference.logits.iter().map(|x| x.to_bits())));
                event.input
            };

            let hidden = score(&a, CallOutcomeV1::Miss);
            assert_eq!(score(&b, CallOutcomeV1::Hit), hidden);
            b.reveal_library_top(owner, owner, 1);
            assert_eq!(score(&b, CallOutcomeV1::Hit), hidden);

            a.reveal_library_top(actor, owner, 1);
            b.reveal_library_top(actor, owner, 1);
            let revealed = score(&a, CallOutcomeV1::Miss);
            let other = score(&b, CallOutcomeV1::Miss);
            assert_ne!(revealed, other);
            assert_eq!(score(&a, CallOutcomeV1::Hit), revealed);
            assert_eq!(score(&b, CallOutcomeV1::Hit), other);
            for world in [&mut a, &mut b] {
                world.shuffle_library(owner).unwrap();
                assert!(world.known_library_cards(actor, owner).is_empty());
                assert_eq!(score(world, CallOutcomeV1::Hit), hidden);
            }
            let stats = cache.lock().unwrap().stats().clone();
            assert_eq!((stats.requests, stats.hits, stats.forwards), (9, 6, 3));
        }
    }

    #[test]
    fn v4_search_clone_preserves_information_both_seats_and_known_cards() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut s = state(actor);
            let opponent = actor.opponent();
            let hand = s.players[opponent.index()].hand[0];
            s.reveal_hand_card(actor, opponent, hand).unwrap();
            s.reveal_library_top(actor, opponent, 1);
            let top = s.players[opponent.index()].library[0];
            let hand_def = s.objects.get(hand).card_def;
            let top_def = s.objects.get(top).card_def;
            let s = FastActorSessionV1::from_v3_fixture_state(s);
            let hash = s.diagnostic_state_hash();
            let bits = tensor_and_output(&s);
            let a = s.kernel_search_redeterminized_clone_v4(8172).unwrap();
            let repeat = s.kernel_search_redeterminized_clone_v4(8172).unwrap();
            let b = s.kernel_search_redeterminized_clone_v4(9381).unwrap();
            assert_ne!(a.diagnostic_state_hash(), hash);
            assert_ne!(a.diagnostic_state_hash(), b.diagnostic_state_hash());
            assert_eq!(a.diagnostic_state_hash(), repeat.diagnostic_state_hash());
            assert_eq!(
                serde_json::to_vec(&a.state).unwrap(),
                serde_json::to_vec(&repeat.state).unwrap()
            );
            for c in [&a, &b] {
                assert_eq!(tensor_and_output(c), bits);
                assert_eq!(c.state.objects.get(hand).card_def, hand_def);
                assert_eq!(c.state.objects.get(top).card_def, top_def);
                for owner in [PlayerId::P0, PlayerId::P1] {
                    assert_eq!(multiset(&s, owner), multiset(c, owner));
                }
            }
            assert_eq!(s.diagnostic_state_hash(), hash);
            assert!(matches!(s.kernel_search_redeterminized_clone_v1(8172),Err(crate::kernel_native_search_opponent_v1::KernelNativeSearchErrorV1::UnsupportedFlatActionContract)));
        }
    }
    #[test]
    fn v4_search_clone_rejects_library_search_and_visible_corruption() {
        let library = FastActorSessionV1::from_v3_fixture_state(
            crate::policy_observation_v6::tests::forest_search_state(false, "Lightning Bolt"),
        );
        assert!(matches!(
            library.kernel_search_redeterminized_clone_v4(1),
            Err(Error::DecisionLocalLibrary)
        ));
        let s = FastActorSessionV1::from_v3_fixture_state(state(PlayerId::P0));
        assert!(matches!(
            s.search_clone_v4_inner(8172, |state, actor| state.players[actor.index()].life -= 1),
            Err(Error::SampleBoundaryChanged)
        ));
    }
    #[test]
    fn boundary_encoding_failure_keeps_stage_and_inner_error() {
        assert_eq!(
            variant_name("InsufficientRefCapacity { required: 9, available: 3 }"),
            "InsufficientRefCapacity"
        );
        assert_eq!(
            variant_name("Action(HiddenActionReference)"),
            "Action(HiddenActionReference)"
        );
        let s = FastActorSessionV1::from_v3_fixture_state(state(PlayerId::P0));
        let FastActorResponseV1::Decision(d) = s.current_response() else {
            panic!("fixture")
        };
        let root = &s.current.as_ref().unwrap().candidates;
        assert!(root.len() >= 2);
        let failure = BoundaryFailure {
            error: Error::InvalidVisibleBinding,
            stage: "action_slice",
            inner: "HiddenActionReference".into(),
        };
        let same = boundary_encoding_failure_v1(&failure, d, root, root);
        assert_eq!(same.kind, "action_slice:HiddenActionReference");
        assert!(same.detail.starts_with("HiddenActionReference; "));
        assert!(same.detail.ends_with("candidates unchanged"));
        let fewer = boundary_encoding_failure_v1(&failure, d, root, &root[..root.len() - 1]);
        let last = root.len() - 1;
        assert!(fewer
            .detail
            .contains(&format!("first differing candidate {last}: root Some(")));
        assert!(fewer.detail.ends_with("sampled None"));
        // A sampled world whose stack item lost its frozen source contract
        // (as when a hook relabels a hidden ability source) fails to encode:
        // the error is unchanged and the sink names the stage and check.
        let unencodable = |state: &mut GameState, actor: PlayerId| {
            let source = state.players[actor.index()].library[0];
            state.stack.push(crate::state::StackItem {
                kind: crate::state::StackItemKind::ActivatedAbility,
                source,
                controller: actor,
                targets: Vec::new(),
                is_copy: false,
                inline_effect: None,
                discarded: Vec::new(),
                is_flashback: false,
                mode_chosen: 0,
                madness_offer: false,
                kicked: false,
                v4: crate::state::StackStateV4::default(),
            });
            Ok(())
        };
        let mut sink = None;
        let result = s.kernel_search_redeterminized_clone_hooked_v4(
            8172,
            V4SearchSampleMode::Legacy,
            unencodable,
            &mut sink,
        );
        assert!(
            matches!(result, Err(Error::SampleBoundaryEncodingFailed)),
            "{:?} {sink:?}",
            result.as_ref().err()
        );
        let recorded = sink.expect("encoding failure recorded");
        assert!(
            recorded.kind.starts_with("decision_input:") && recorded.kind.ends_with("@extensions"),
            "{recorded:?}"
        );
        assert!(
            recorded.detail.contains("candidates unchanged"),
            "{recorded:?}"
        );
        // Without a sink the same sample gives the same error.
        assert!(matches!(
            s.search_clone_v4_mode_inner(8172, V4SearchSampleMode::Legacy, unencodable, None, None),
            Err(Error::SampleBoundaryEncodingFailed)
        ));
    }
    #[test]
    fn v4_search_clone_rejects_legacy_contract_and_terminal() {
        let old = FastActorSessionV1::reset_with_limits(23, 91, 1000, 1000);
        assert!(matches!(
            old.kernel_search_redeterminized_clone_v4(1),
            Err(Error::UnsupportedActionContract)
        ));
        let mut state = ready_state();
        state.players[0].has_lost = true;
        let terminal = FastActorSessionV1::from_v3_fixture_state(state);
        assert!(matches!(
            terminal.kernel_search_redeterminized_clone_v4(1),
            Err(Error::NoLiveDecision)
        ));
    }
    #[test]
    fn v4_search_clone_preserves_hidden_trigger_frozen_sources() {
        let (mut state, hunter, _, _) =
            crate::rl_session::avenging_hunter_undercity_arena_choose_targets_state_v1(false);
        let (hidden, sources) = crate::rl_session::hidden_order_triggers_state_v1(2);
        // Use two different existing V4 hidden-source fixture forms.
        crate::rl_session::shuffle_trigger_source_into_library_v1(&mut state, hunter, PlayerId::P0);
        assert_eq!(sources.len(), 2);
        for mut state in [state, hidden] {
            for owner in [PlayerId::P0, PlayerId::P1] {
                for name in ["Forest", "Island", "Mountain"] {
                    put(&mut state, owner, name, Zone::Library);
                }
            }
            let s = FastActorSessionV1::from_v3_fixture_state(state);
            let bits = tensor_and_output(&s);
            let c = s.kernel_search_redeterminized_clone_v4(8172).unwrap();
            assert_ne!(s.diagnostic_state_hash(), c.diagnostic_state_hash());
            assert_eq!(bits, tensor_and_output(&c));
            for owner in [PlayerId::P0, PlayerId::P1] {
                assert_eq!(multiset(&s, owner), multiset(&c, owner));
            }
        }
    }
    #[test]
    fn v4_search_clone_hidden_source_step_probe() {
        let (mut state, hunter, _, _) =
            crate::rl_session::avenging_hunter_undercity_arena_choose_targets_state_v1(false);
        crate::rl_session::shuffle_trigger_source_into_library_v1(&mut state, hunter, PlayerId::P0);
        for name in ["Forest", "Island", "Mountain"] {
            put(&mut state, PlayerId::P0, name, Zone::Library);
        }
        let original = FastActorSessionV1::from_v3_fixture_state(state);
        let FastActorResponseV1::Decision(d) = original.current_response() else {
            panic!("fixture")
        };
        let definition = original.state.objects.get(hunter).card_def;
        let mut moved = false;
        let position = original.state.players[0]
            .library
            .iter()
            .position(|id| *id == hunter)
            .unwrap();
        let mut direct = original.clone();
        let normal = direct.step(d.episode_id, d.step, 0).unwrap();
        for seed in 1..=32 {
            let mut sample = original
                .kernel_search_redeterminized_clone_v4(seed)
                .unwrap();
            assert_eq!(sample.state.objects.get(hunter).card_def, definition);
            moved |= sample.state.players[0]
                .library
                .iter()
                .position(|id| *id == hunter)
                .unwrap()
                != position;
            assert_eq!(tensor_and_output(&original), tensor_and_output(&sample));
            assert_eq!(sample.step(d.episode_id, d.step, 0).unwrap(), normal);
        }
        assert!(
            moved,
            "historical identity must not pin unknown library position"
        );
    }
}
