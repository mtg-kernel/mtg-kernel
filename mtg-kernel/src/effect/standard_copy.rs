//! Optional retargeting of a spell snapshot, independently for every target.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CopyTargetChoice {
    pub spell: Box<StackItem>,
    pub targets: Vec<Target>,
    pub contracts: Vec<StackTargetContractV4>,
    pub path: Vec<u16>,
    pub remaining: Vec<EffectFrame>,
}
/// The state in which the interpreter stages and finishes a copy's target
/// choice: the resolving ability is off the stack (pop-before-effects) and
/// its continuation is taken. A public boundary shows both again, so the
/// pending choice is checked in this view. Otherwise a copy that may target
/// a triggered ability (Consign to Memory's replicate copy) would see the
/// resolving copy trigger as a new candidate.
pub(super) fn staging_view(
    state: &GameState,
    pending: &EffectContinuation,
) -> Result<GameState, String> {
    let index = crate::engine::resolution_cast_v1::resolving_index(
        state,
        pending.resolving_item.v4.stack_item_id,
    )
    .filter(|&index| state.stack.get(index) == Some(&pending.resolving_item))
    .ok_or("copy target choice lost its resolving row")?;
    let mut view = state.clone();
    view.stack.remove(index);
    view.engine.pending_effect = None;
    Ok(view)
}
pub(super) fn validate(
    state: &GameState,
    pending: &EffectContinuation,
    choice: &CopyTargetChoice,
) -> Result<(), String> {
    crate::engine::validate_copy_snapshot(state, &choice.spell)?;
    let root = validated_definition_owned_root_effect(state, pending)?;
    if effect_op_at_path(&root, &choice.path)
        != Some(&EffectOp::CopySpellSnapshot {
            spell: choice.spell.clone(),
        })
        || choice.remaining != pending.frames
        || choice.targets.len() != choice.contracts.len()
        || choice.targets.len() > choice.spell.targets.len()
    {
        return Err("spell copy continuation changed".into());
    }
    if !crate::engine::copy_prefix_can_complete_in_scope(
        state,
        &choice.spell,
        pending.ctx.controller,
        &choice.targets,
        &choice.contracts,
        crate::engine::copy_target_scope_v1(&pending.resolving_item, &choice.spell),
    )? {
        return Err("copy retarget prefix has no legal final assignment".into());
    }

    Ok(())
}
pub(super) fn candidates(
    state: &GameState,
    pending: &EffectContinuation,
    choice: &CopyTargetChoice,
) -> Result<Vec<EffectTargetCandidate>, String> {
    let scope = crate::engine::copy_target_scope_v1(&pending.resolving_item, &choice.spell);
    Ok(crate::engine::copy_replacement_targets_in_scope(
        state,
        &choice.spell,
        pending.ctx.controller,
        &choice.targets,
        scope,
    )?
    .into_iter()
    .map(|target| {
        let mut targets = choice.targets.clone();
        let mut contracts = choice.contracts.clone();
        targets.push(target);
        contracts.push(
            StackTargetContractV4::try_capture(state, target)
                .ok_or("a copy target records no source")?,
        );
        crate::engine::copy_prefix_can_complete_in_scope(
            state,
            &choice.spell,
            pending.ctx.controller,
            &targets,
            &contracts,
            scope,
        )
        .map(|possible| possible.then_some(target))
    })
    .collect::<Result<Vec<_>, String>>()?
    .into_iter()
    .flatten()
    .map(|target| EffectTargetCandidate {
        expected_object: match target {
            Target::Object(object) => Some(EffectObjectBinding {
                object,
                expected_zone: state.objects.get(object).zone,
                expected_zone_change_count: state.objects.get(object).zone_change_count,
            }),
            _ => None,
        },
        target,
    })
    .collect())
}
/// Whether a saved menu holds exactly the `expected` candidates, each as
/// often as expected, in any order.
pub(super) fn same_candidates(
    menu: &[EffectTargetCandidate],
    expected: &[EffectTargetCandidate],
) -> bool {
    let count = |list: &[EffectTargetCandidate], candidate: &EffectTargetCandidate| {
        list.iter().filter(|other| *other == candidate).count()
    };
    menu == expected
        || (menu.len() == expected.len()
            && menu
                .iter()
                .all(|candidate| count(menu, candidate) == count(expected, candidate)))
}
pub(super) fn stage(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    choice: CopyTargetChoice,
) -> Result<bool, String> {
    validate(state, pending, &choice)?;
    if choice.targets.len() == choice.spell.targets.len() {
        if thousand_year_storm_v1::selected(state, &pending.resolving_item) {
            // New progress validation and child publication commit together.
            // Every exit carries the staged work back, and a crossing is then
            // latched in `state` (round 21, A1).
            crate::step_bound_v1::staged_transaction_v1(state, |staged| {
                let before = staged.stack.len();
                if staged.thousand_year_storm_consumer_v1 {
                    let owner =
                        thousand_year_storm_v1::targets::copy_owner(staged, pending, &choice.path)?;
                    crate::engine::materialize_storm_copy_snapshot(
                        staged,
                        &choice.spell,
                        pending.ctx.controller,
                        choice.targets,
                        choice.contracts,
                        owner,
                    )?;
                } else {
                    crate::engine::materialize_copy_snapshot(
                        staged,
                        &choice.spell,
                        pending.ctx.controller,
                        choice.targets,
                        choice.contracts,
                    )?;
                    thousand_year_storm_v1::note_copy(staged, pending, &choice.path, before)?;
                }
                Ok(())
            })
            .map_err(crate::step_bound_v1::StopV1::into_native_v1)?;
        } else {
            crate::engine::materialize_copy_in_scope(
                state,
                &choice.spell,
                pending.ctx.controller,
                choice.targets,
                choice.contracts,
                crate::engine::copy_target_scope_v1(&pending.resolving_item, &choice.spell),
            )
            .map_err(crate::step_bound_v1::StopV1::into_native_v1)?;
            #[cfg(feature = "popular-202612-fixtures")]
            crate::popular_w04_v1::note_casualty_copy(state, pending, &choice.spell);
        }
        return Ok(false);
    }
    let legal = candidates(state, pending, &choice)?;
    let min_targets = u16::from(!can_keep(state, pending, &choice)?);
    if legal.is_empty() && min_targets != 0 {
        return Err("copy target slot has no valid continuation".into());
    }
    pending.choice = Some(PendingEffectChoice::SelectTargets {
        player: pending.ctx.controller,
        path: choice.path.clone(),
        selected: Vec::new(),
        legal,
        min_targets,
        max_targets: 1,
        ordered: false,
        purpose: EffectTargetSelectionPurpose::CopyTarget { choice },
    });
    Ok(true)
}
pub(super) fn finish(
    state: &mut GameState,
    pending: &mut EffectContinuation,
    mut choice: CopyTargetChoice,
    selected: Option<EffectTargetCandidate>,
) -> Result<bool, String> {
    validate(state, pending, &choice)?;
    let index = choice.targets.len();
    if index >= choice.spell.targets.len() {
        return Err("copy target index out of bounds".into());
    }
    let (target, contract) = if let Some(selected) = selected {
        if !candidates(state, pending, &choice)?.contains(&selected) {
            return Err("copy target selection is stale".into());
        }
        (
            selected.target,
            StackTargetContractV4::try_capture(state, selected.target)
                .ok_or("the chosen copy target records no source")?,
        )
    } else {
        if !can_keep(state, pending, &choice)? {
            return Err("keeping this target would prevent a legal final copy".into());
        }
        (
            choice.spell.targets[index],
            choice.spell.v4.target_contracts[index],
        )
    };
    choice.targets.push(target);
    choice.contracts.push(contract);
    stage(state, pending, choice)
}

pub(super) fn can_keep(
    state: &GameState,
    pending: &EffectContinuation,
    choice: &CopyTargetChoice,
) -> Result<bool, String> {
    let i = choice.targets.len();
    if i >= choice.spell.targets.len() {
        return Ok(false);
    }
    let mut targets = choice.targets.clone();
    let mut contracts = choice.contracts.clone();
    targets.push(choice.spell.targets[i]);
    contracts.push(choice.spell.v4.target_contracts[i]);
    crate::engine::copy_prefix_can_complete_in_scope(
        state,
        &choice.spell,
        pending.ctx.controller,
        &targets,
        &contracts,
        crate::engine::copy_target_scope_v1(&pending.resolving_item, &choice.spell),
    )
}
