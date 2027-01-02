//! Fresh-lineage (V4 contract) action-slice encoding, additive sibling of
//! `flat_action_v3.rs`. The V3/frozen path (`flat_visible_action_object_v2`,
//! `flat_visible_action_object_components_v1`,
//! `pending_trigger_frozen_source_components_v1`,
//! `flat_build_action_cache_v2`, `encode_current_flat_action_slice_v3`) is
//! never called from here and is left byte-identical.
//!
//! This module generalizes the single-position (`Decision::ChooseTargets`
//! on `pending_triggers[0]` only) frozen-source fallback the V3 path already
//! has to every position in `state.engine.pending_triggers`, so
//! `Decision::OrderTriggers` (and `ChooseTargets` for any position) can name
//! a hidden same-controller pending trigger's source by its frozen
//! `PendingTrigger::source_contract` instead of failing with
//! `HiddenActionReference`.
//!
//! This is a self-contained, cache-free re-derivation of
//! `flat_build_action_cache_v2` + `encode_current_flat_action_slice_v3`'s
//! combined logic (it does not read or write `current.flat_action_cache_v2`,
//! recomputing fresh on every call), so no shared session cache field needs
//! a V4 variant added to it.
//!
//! Position-based, not arena-id-based (adversarial-review fix): two
//! simultaneously hidden pending triggers can share one live source object
//! (one permanent with two abilities both triggering off the same event,
//! then shuffled into the library together), so resolving a hidden
//! reference by scanning `state.engine.pending_triggers` for the first
//! entry matching a live `arena_id` cannot disambiguate them -- both
//! positions would resolve to the same (first) match. This module instead
//! resolves each `PendingSources` reference by its own POSITION (the
//! `order_index` `flat_action_core_and_refs_v1` already threads through
//! `emit_ref`, equal to 0 for every non-`OrderTriggers` role and to the
//! pending-source index for `OrderTriggers`, matching
//! `Decision::OrderTriggers { pending }`'s own prefix-of-`state.engine.
//! pending_triggers` invariant), never by arena-id search, so two hidden
//! positions sharing one physical card never collapse into one. This
//! composes with `flat_policy_v2.rs`'s `register_extensions_v4`, which (per
//! its own doc comment) always inserts one registry row per hidden
//! position for the same reason.
//!
//! Item 14 (plan): [`frozen_pending_trigger_semantic_v4`] is the V4
//! producer that substitutes a hidden position's frozen `source_contract`
//! fields for the raw live `card_ref`, applied to a cloned candidate
//! semantic inside this module -- `rl.rs`'s `core_surface_action_candidates_v1`
//! (the `Decision::OrderTriggers` arm at ~2988-2993, and its `ChooseTarget`/
//! `FinishTargetSelection` arms) is never touched and keeps producing the
//! raw, unconditional `card_ref` this function reads as input.

use super::*;
#[cfg(test)]
pub(crate) use search_state::library_tests::{
    fixture as search_library_fixture_v3, sampling_fixture as search_sampling_fixture_v3,
};

/// Census keeps physical slots and may relabel unknown card definitions.
/// Frozen source provenance must never point at a relabeled incarnation.
pub(super) fn census_hidden_source_conflicts_v1(
    state: &crate::state::GameState,
    changed: &[ObjectId],
) -> bool {
    // A frozen source can survive its move into a hidden zone. Relabeling
    // that physical object is unsafe even after its generation has advanced.
    retained_source_conflicts(state, |id, _| changed.contains(&id), |_, _| false)
}

#[cfg(feature = "limited-fdn-fixtures")]
pub(super) fn limited_public_source_pins_v3(
    state: &crate::state::GameState,
    viewer: crate::ids::PlayerId,
    sampled_history: &crate::sampled_history_v1::CustodyV1,
) -> Result<Vec<ObjectId>, String> {
    let projection = std::cell::OnceCell::new();
    let pins = std::cell::RefCell::new(Vec::new());
    let conflict = retained_source_conflicts(
        state,
        |id, generation| {
            let projection = projection.get_or_init(|| {
                crate::infoset_v1::projection::project_v2(
                    state,
                    state.observation_journal.notes(),
                    viewer,
                )
            });
            let continuous = projection.tracked(id)
                && matches!((projection.current_span(id), projection.span_of(id, generation)),
                    (Some(current), Some(observed)) if current.start_pos != u32::MAX
                        && generation >= current.start_gen && std::ptr::eq(current, observed));
            if continuous {
                pins.borrow_mut().push(id);
            }
            !continuous
        },
        |item, source| {
            // Named reveals and known library positions retain their usual
            // constraints. An old ability does not pin a hidden copy to a slot.
            state.objects.try_get(source.source).is_some_and(|live| {
                live.zone == Zone::Library || (live.zone == Zone::Hand && live.owner != viewer)
            }) && sampled_history
                .ability_source_face(state, item, *source)
                .is_some()
        },
    );
    if conflict {
        return Err("source lacks continuous public provenance".into());
    }
    let mut pins = pins.into_inner();
    pins.sort_unstable();
    pins.dedup();
    Ok(pins)
}

#[cfg(all(test, feature = "limited-fdn-fixtures"))]
#[test]
fn closed_list_v3_source_guard_ignores_a_hidden_alias_after_a_visible_departure() {
    use crate::event::{propose_and_commit, ProposedEvent};
    use crate::state::{AbilitySourceContractV4, GameState, Zone};

    let lembas = crate::card_def::card_id_by_name("Lembas").unwrap();
    let island = crate::card_def::card_id_by_name("Island").unwrap();
    for viewer in [PlayerId::P0, PlayerId::P1] {
        let owner = viewer.opponent();
        let mut decks = [vec![island], vec![island]];
        decks[owner.index()] = vec![lembas, lembas];
        let mut state =
            GameState::new_from_libraries(&decks[0], &decks[1], crate::rl::card_name, 552);
        state.reveal_meaning_v3.enable();
        let source = state.players[owner.index()].library[0];
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(source, Zone::Graveyard),
        );
        let contract = AbilitySourceContractV4::capture(&state, source);
        let keep_source = |state: &mut GameState| {
            state
                .engine
                .pending_triggers
                .push(crate::trigger::PendingTrigger {
                    controller: owner,
                    source,
                    effect: crate::effect::EffectOp::Sequence(Vec::new()),
                    is_madness_offer: false,
                    kicked: false,
                    target_spec: crate::card_def::TargetSpec::None,
                    targets: Vec::new(),
                    target_contracts: Vec::new(),
                    placement_ordered: false,
                    source_contract: Some(contract),
                    granted_by: None,
                    optional_additional_cost_paid: None,
                    paid_cost_refs: Vec::new(),
                });
        };
        let mut continuous = state.clone();
        keep_source(&mut continuous);
        assert_eq!(
            limited_public_source_pins_v3(&continuous, viewer, &Default::default()).unwrap(),
            vec![source]
        );
        propose_and_commit(&mut state, ProposedEvent::zone_change(source, Zone::Hand));
        propose_and_commit(&mut state, ProposedEvent::draw(owner));
        let twin = state.players[owner.index()]
            .hand
            .iter()
            .copied()
            .find(|&id| id != source)
            .unwrap();
        let variant = |departing| {
            let mut sample = state.clone();
            propose_and_commit(
                &mut sample,
                ProposedEvent::zone_change(departing, Zone::Graveyard),
            );
            keep_source(&mut sample);
            sample
        };
        let a = variant(source);
        let b = variant(twin);
        assert_eq!(
            a.reveal_meaning_v3.transcript(viewer),
            b.reveal_meaning_v3.transcript(viewer)
        );
        assert!(!census_hidden_source_conflicts_v1(
            &a,
            &a.players[owner.index()].hand
        ));
        assert!(census_hidden_source_conflicts_v1(
            &b,
            &b.players[owner.index()].hand
        ));
        for world in [&a, &b] {
            assert_eq!(
                limited_public_source_pins_v3(world, viewer, &Default::default()),
                Err("source lacks continuous public provenance".into())
            );
        }
    }
}

fn retained_source_conflicts(
    state: &crate::state::GameState,
    same: impl Fn(ObjectId, u32) -> bool,
    release_primary: impl Fn(&crate::state::StackItem, &crate::state::AbilitySourceContractV4) -> bool,
) -> bool {
    let attachment = |source: &crate::state::AbilitySourceContractV4| {
        source
            .attached_to
            .is_some_and(|x| same(x.object, x.zone_change_count))
    };
    let ability = |source: &crate::state::AbilitySourceContractV4| {
        same(source.source, source.zone_change_count) || attachment(source)
    };
    let stack = |item: &crate::state::StackItem| {
        item.v4
            .ability_source_contract
            .as_ref()
            .is_some_and(|source| {
                (!release_primary(item, source) && same(source.source, source.zone_change_count))
                    || attachment(source)
            })
            || item.v4.granted_by.as_ref().is_some_and(&ability)
            || item
                .v4
                .hidden_ability_source
                .is_some_and(|x| same(x.object, x.zone_change_count))
            || item
                .v4
                .madness_source_contract
                .is_some_and(|x| same(x.source, x.zone_change_count))
            || item
                .v4
                .source_contract
                .as_ref()
                .is_some_and(|x| same(x.source, x.zone_change_count))
    };
    crate::optional_trigger_public_v1::held(state)
        .into_iter()
        .any(|trigger| {
            trigger.source_contract.as_ref().is_some_and(&ability)
                || trigger.granted_by.as_ref().is_some_and(&ability)
        })
        || state.stack.iter().any(&stack)
        || state
            .engine
            .pending_effect
            .as_ref()
            .is_some_and(|pending| stack(&pending.resolving_item))
}
mod search_state;
pub(super) fn redeterminize_call_v62(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_call_v62(state, actor, seed)
}
pub(super) fn same_current_unknown_pool_v69(
    before: &crate::state::GameState,
    current: &crate::state::GameState,
    actor: crate::ids::PlayerId,
) -> bool {
    search_state::same_current_unknown_pool_v69(before, current, actor)
}
pub(super) fn redeterminize_muldrotha_v71(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_muldrotha_v71(state, actor, seed)
}
pub(super) fn redeterminize_tinybones_v72(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_tinybones_v72(state, actor, seed)
}
pub(super) fn redeterminize_liliana_v73(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_liliana_v73(state, actor, seed)
}
pub(super) fn redeterminize_kaito_v75(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_kaito_v75(state, actor, seed)
}
pub(super) fn redeterminize_chandra_v74(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_chandra_v74(state, actor, seed)
}
pub(super) fn redeterminize_genesis_wave_v69(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_genesis_wave_v69(state, actor, seed)
}
pub(super) fn redeterminize_end_turn_v68(
    state: &mut crate::state::GameState,
    actor: crate::ids::PlayerId,
    seed: u64,
) -> Result<(), search_state::V4SearchStateErrorV1> {
    search_state::redeterminize_end_turn_v68(state, actor, seed)
}

use crate::ids::{ObjectId, PlayerId};
use crate::state::Zone;
pub(super) mod attack_count_v1;
pub(crate) use search_state::future_chance_seed_v3;
pub(crate) use search_state::PreparedV4SearchRootV1;
pub(crate) use search_state::SlotFilterV1;
pub(crate) use search_state::V4BoundaryEncodingFailureV1;
pub(crate) use search_state::V4BoundaryScratchV1;
pub(crate) use search_state::V4SearchActionTokenV1;
pub(crate) use search_state::V4SearchSampleMode;
pub(crate) use search_state::V4SearchStateErrorV1;

/// Local (V4-only) analog of `FlatResolvedActionObjectV2`. Two real defects
/// were found in real gameplay by conflating `arena_id` and `position` in
/// this type's dedup/consistency key; both are fixed by the fields below.
///
/// Defect 1 (`InvalidActionReference`): a `Source`-role reference for a
/// `PendingEffect`-context historical row is frozen at the object's
/// zone/`zone_change_count` from when the effect became pending (resolved
/// via the extension-row match in
/// [`flat_visible_action_object_extension_aware_v4`]), while a different
/// role's reference to the SAME physical `arena_id` (for example a
/// `TargetObject` naming a legal target) names the object's CURRENT
/// zone/`zone_change_count`, which can differ if the object has moved zones
/// since the effect became pending (for example battlefield-then-library).
/// Both roles default `position` to 0 (only `OrderTriggers` ever produces a
/// nonzero `order_index`), so `arena_id` and `position` alone collided even
/// though the two references, and their correctly-resolved objects, are
/// legitimately different. Fix: the full `reference` is now part of the
/// key too, so two references naming different points in one object's
/// history are tracked as distinct entries -- resolved the same way
/// `register_extensions_v4` resolves the analogous shared-physical-source
/// case, as two independently valid rows, never a forced mismatch.
///
/// Defect 2 (`DuplicateCanonicalObject`): the mirror-image mistake. Two
/// `OrderTriggers` positions (0 and 1) whose *physical* source is the same
/// VISIBLE (not hidden) permanent both resolve through the
/// position-INSENSITIVE ordinary zone lookup (see `position_sensitive`
/// below): the object is visible, so
/// `pending_trigger_frozen_source_components_v4`'s hidden check fails for
/// both positions, and the ordinary fallback's ordinal depends only on the
/// object's own live zone, never on `position`. Both positions therefore
/// legitimately resolve to the byte-identical row (same `reference`, same
/// object) -- exactly as V3's plain arena_id-only dedup would collapse them
/// -- yet keying strictly on `(arena_id, position, reference)` still forced
/// them apart (`position` differs), so the second one was rejected as a
/// canonical-key collision against the first. Fix: `position` is only part
/// of the "already resolved" key when the resolution that produced the
/// EXISTING entry was itself position-sensitive (i.e. actually came from
/// `pending_trigger_frozen_source_components_v4`, whose ordinal genuinely
/// depends on `position`); otherwise two positions naming the identical
/// `(arena_id, reference)` share one entry, matching V3's behavior for the
/// visible case (V3 has no position-sensitive path at all). A single
/// physical source cannot be position-sensitive at one position and not at
/// another within one decision: hiddenness is a property of the live
/// object alone (`pending_trigger_hidden_source_v1` reads only
/// `state.objects`/`state.library_knowledge`, never `position`), so this
/// split is unambiguous.
///
/// Defect 3 (`InvalidActionReference`, #454): a bounce land's "return a land
/// you control" choice names the land as the pending effect's `Source` and
/// as a legal target with the identical `reference`. The `Source` role
/// resolves to the `HistoricalPublicSource` row and the target role to the
/// live battlefield row, so one key held two different objects. Fix: the
/// "already resolved" match also requires the same object group, keeping the
/// historical source apart from the live target as two rows (the scorer
/// maps both onto the one live model row, as `register_extensions_v3` does
/// for a validated historical source). Every match that succeeded before
/// had an equal object and so an equal group, so a menu that encoded before
/// keeps the identical entries, order and indices; only this refusal
/// changes. `flat_action_v5.rs` applies the same key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FlatResolvedActionObjectV4 {
    arena_id: u32,
    position: u32,
    reference: CardStableRefV1,
    position_sensitive: bool,
    object: FlatActionObjectV2,
}

/// V4 producer (plan item 14, #671/#673/#674): rewrites a candidate's
/// `ActionSemanticV1` so a hidden or ceased same-controller pending trigger's
/// source is named by its frozen `PendingTrigger::source_contract` identity
/// instead of the raw live `card_ref`: for every position in
/// `Decision::OrderTriggers`'s `pending_sources`, for `Decision::ChooseTargets`
/// (`ChooseTarget`/`FinishTargetSelection`) at position 0, and for
/// `Decision::ChooseTriggerMode` (`ChooseSpellMode` gated by
/// [`crate::engine::pending_trigger_choose_mode_active_v1`]) at position 0.
/// A position is substituted only when
/// [`crate::trigger::pending_trigger_frozen_source_v4`] confirms it is
/// genuinely hidden or ceased and the live `arena_id` still matches that
/// position's own pending trigger; otherwise the reference is left as the
/// ordinary live `card_ref`, resolving through the normal (non-frozen) path
/// exactly as it would for V3. Every other `ActionSemanticV1` variant (and
/// `ChooseSpellMode` during `pending_cast`) passes through unchanged.
pub(crate) fn frozen_pending_trigger_semantic_v4(
    state: &crate::state::GameState,
    semantic: ActionSemanticV1,
) -> ActionSemanticV1 {
    let frozen_at =
        |position: usize, live: &CardStableRefV1, actor: PlayerSeatV1| -> CardStableRefV1 {
            let Some(pending) = state.engine.pending_triggers.get(position) else {
                return live.clone();
            };
            if PlayerSeatV1::from(pending.controller) != actor || pending.source.0 != live.arena_id
            {
                return live.clone();
            }
            let Some(contract) = pending.source_contract else {
                return live.clone();
            };
            // Hidden, or ceased to exist (a token that died before its
            // triggers were placed): the live ref cannot be resolved.
            if !crate::trigger::pending_trigger_frozen_source_v4(state, pending) {
                return live.clone();
            }
            CardStableRefV1 {
                arena_id: pending.source.0,
                card_db_id: contract.card_def,
                owner: contract.owner.into(),
                controller: contract.controller.into(),
                zone: contract.zone,
                zone_change_count: contract.zone_change_count,
            }
        };
    match semantic {
        ActionSemanticV1::OrderTriggers {
            actor,
            mut pending_sources,
            order,
        } => {
            for (position, source) in pending_sources.iter_mut().enumerate() {
                *source = frozen_at(position, source, actor);
            }
            ActionSemanticV1::OrderTriggers {
                actor,
                pending_sources,
                order,
            }
        }
        #[cfg(feature = "limited-fdn-fixtures")]
        ActionSemanticV1::ChooseTriggerOrderNext {
            actor,
            source,
            trigger_index,
            ordered_prefix,
            pending_count,
        } => {
            let source = frozen_at(trigger_index, &source, actor);
            ActionSemanticV1::ChooseTriggerOrderNext {
                actor,
                source,
                trigger_index,
                ordered_prefix,
                pending_count,
            }
        }
        ActionSemanticV1::ChooseTarget {
            actor,
            source,
            remaining,
            target,
        } => {
            let source = frozen_at(0, &source, actor);
            ActionSemanticV1::ChooseTarget {
                actor,
                source,
                remaining,
                target,
            }
        }
        ActionSemanticV1::FinishTargetSelection {
            actor,
            source,
            selected_count,
        } => {
            let source = frozen_at(0, &source, actor);
            ActionSemanticV1::FinishTargetSelection {
                actor,
                source,
                selected_count,
            }
        }
        ActionSemanticV1::ChooseSpellMode {
            actor,
            source,
            mode_index,
            mode_count,
        } if crate::engine::pending_trigger_choose_mode_active_v1(state) => {
            let source = frozen_at(0, &source, actor);
            ActionSemanticV1::ChooseSpellMode {
                actor,
                source,
                mode_index,
                mode_count,
            }
        }
        other => other,
    }
}

/// `Zone::Library` fallback for a V4 action reference at a known
/// `position` (0 for `ChooseTargets`, the pending-source index for
/// `OrderTriggers`). Position-based: looks up `state.engine.pending_triggers[position]`
/// directly (no arena-id scan), so two hidden positions sharing one
/// physical source object each resolve independently. Verifies `reference`
/// actually carries that position's exact frozen contract fields (which
/// [`frozen_pending_trigger_semantic_v4`] should already have substituted)
/// before treating it as the frozen fallback; a mismatch returns `None`
/// (falls through to the ordinary, non-frozen resolution below, which then
/// fails loudly with `HiddenActionReference` for a still-hidden position --
/// never a silent guess).
fn pending_trigger_frozen_source_components_v4(
    state: &crate::state::GameState,
    actor: PlayerId,
    position: u32,
    reference: &CardStableRefV1,
) -> Result<Option<FlatVisibleActionObjectComponentsV1>, FlatActionDecisionSliceErrorV1> {
    let index = usize::try_from(position)
        .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?;
    let Some(pending) = state.engine.pending_triggers.get(index) else {
        return Ok(None);
    };
    if pending.controller != actor || pending.source.0 != reference.arena_id {
        return Ok(None);
    }
    let Some(contract) = pending.source_contract else {
        return Ok(None);
    };
    if !crate::trigger::pending_trigger_frozen_source_v4(state, pending) {
        return Ok(None);
    }
    if reference.card_db_id != contract.card_def
        || reference.owner != contract.owner.into()
        || reference.controller != contract.controller.into()
        || reference.zone != contract.zone
        || reference.zone_change_count != contract.zone_change_count
    {
        return Ok(None);
    }
    let ordinal = crate::trigger::historical_public_source_ordinal_ceiling_v1(state)
        .and_then(|ceiling| ceiling.checked_add(position))
        .ok_or(FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?;
    Ok(Some(FlatVisibleActionObjectComponentsV1 {
        card_db_id: contract.card_def,
        group: FlatActionObjectGroupV1::HistoricalPublicSource,
        actor_visible_ordinal: usize::try_from(ordinal)
            .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?,
        owner_relative: flat_relative_seat_v1(contract.owner.into(), actor.into())?,
        controller_relative: flat_relative_seat_v1(contract.controller.into(), actor.into())?,
        zone: flat_zone_v1(contract.zone),
        zone_change_count: contract.zone_change_count,
    }))
}

/// V4-only stack-ordinal resolution. A card that is itself a spell on the
/// stack can simultaneously source a `TriggerCondition::CastSelf`/
/// `home_zone: Zone::Stack` triggered ability of its own (Writhing
/// Chrysalis's cast trigger, `trigger.rs`'s `WRITHING_CHRYSALIS_TRIGGERS` --
/// the only card using this shape at the time of this fix), which places a
/// SECOND `StackItem` on the stack whose `source` is the identical
/// `arena_id` as the spell (a `home_zone: Zone::Stack` trigger is sourced
/// from the stack object that spawned it, which is the spell itself). The
/// shared `flat_stack_action_object_ordinal_v1` (`rl_session.rs`, also
/// called by the frozen V3 path) scans for `item.source == object_id` and
/// deliberately refuses to guess when two or more stack items match,
/// returning `InvalidActionReference` -- correct when the ambiguity is
/// genuine, but a real V4 fresh-lineage game (campaign-001 block 1, seed
/// 3157112932801185221, Terror vs Wildfire) hit it for a `TargetObject`
/// reference that names the SPELL unambiguously (Terror's own `Counterspell`
/// choosing its only legal target: Writhing Chrysalis's spell, while
/// Writhing Chrysalis's own cast trigger also sits on the stack one
/// position above it) -- Counterspell can only ever target a spell, never
/// an ability, so the reference cannot mean the triggered ability.
///
/// A `StackItem` actually carries the distinction the shared scan ignores:
/// `kind`. The object's own spell presence is always the unique entry with
/// `source == object_id && kind == StackItemKind::Spell` -- an ability's
/// entry never claims to BE the object, only to be sourced FROM it. An
/// ordinary object reference names the object's own zone presence, exactly
/// as every other zone arm in `flat_visible_action_object_components_v4`
/// resolves to the object's own position and never some other thing's, so
/// it always means that spell entry when one exists, even while an ability
/// sourced from the same object also sits on the stack. Falls back to the
/// shared, unmodified `flat_stack_action_object_ordinal_v1` -- byte-identical
/// to what V3 still calls, so V3's own resolution (including its
/// `detached_matches`/resolving-spell-popped-before-an-optional-cost case)
/// is untouched -- whenever no unique spell entry exists, so no case that
/// path already resolves (correctly or by its own defensive error) changes.
fn flat_stack_action_object_ordinal_v4(
    state: &crate::state::GameState,
    object_id: ObjectId,
    controller: PlayerId,
) -> Result<usize, FlatActionDecisionSliceErrorV1> {
    let mut spell_positions = state.stack.iter().enumerate().filter(|(_, item)| {
        item.source == object_id && item.kind == crate::state::StackItemKind::Spell
    });
    match (spell_positions.next(), spell_positions.next()) {
        (Some((ordinal, _)), None) => Ok(ordinal),
        (None, _) => flat_stack_action_object_ordinal_v1(state, object_id, controller),
        (Some(_), Some(_)) => Err(FlatActionDecisionSliceErrorV1::InvalidActionReference),
    }
}

/// Fork of `flat_visible_action_object_components_v1`: every non-`Library`
/// arm is byte-identical; the frozen/hidden fallback
/// ([`pending_trigger_frozen_source_components_v4`]) is now checked FIRST
/// (a frozen reference's `zone`/`zone_change_count` intentionally do not
/// match the live object's current, post-shuffle state -- that mismatch is
/// exactly how a frozen reference is recognized, not an ordinary
/// consistency error), with `position` threaded through from the caller
/// instead of derived by scanning for a matching `arena_id`.
///
/// Resolves the components for a reference, and reports whether the
/// resolution was *position-sensitive*: `true` only when
/// [`pending_trigger_frozen_source_components_v4`] actually produced the
/// result (its ordinal is `ceiling + position`, so two different positions
/// for the same physical source genuinely need distinct rows there). Every
/// other arm (the ordinary zone-based lookup below) computes its ordinal
/// purely from the object's own live zone state, independent of `position`,
/// so two different positions resolving the SAME visible object through
/// this path always compute the identical result and must be allowed to
/// share one row -- exactly as V3's plain arena_id dedup already does for
/// the same case (V3 has no position-sensitive path at all). Callers use
/// this to decide whether `position` belongs in their own dedup key; see
/// `FlatResolvedActionObjectV4`'s doc comment.
fn flat_visible_action_object_components_v4(
    state: &crate::state::GameState,
    actor: PlayerId,
    position: u32,
    reference: &CardStableRefV1,
) -> Result<(FlatVisibleActionObjectComponentsV1, bool), FlatActionDecisionSliceErrorV1> {
    if let Some(components) =
        pending_trigger_frozen_source_components_v4(state, actor, position, reference)?
    {
        return Ok((components, true));
    }
    let object_id = ObjectId(reference.arena_id);
    let object = state
        .objects
        .try_get(object_id)
        .ok_or(FlatActionDecisionSliceErrorV1::InvalidActionReference)?;
    let owner: PlayerSeatV1 = object.owner.into();
    let controller: PlayerSeatV1 = object.controller.into();
    if crate::rl::projected_card_def(state, object_id, object.zone_change_count)
        != reference.card_db_id
        || owner != reference.owner
        || controller != reference.controller
        || object.zone != reference.zone
        || object.zone_change_count != reference.zone_change_count
    {
        return Err(FlatActionDecisionSliceErrorV1::InvalidActionReference);
    }
    let zone_position = |objects: &[ObjectId]| objects.iter().position(|&id| id == object_id);
    let (group, ordinal) = match object.zone {
        Zone::Hand if object.owner == actor => (
            FlatActionObjectGroupV1::SelfHand,
            zone_position(&state.players[actor.index()].hand)
                .ok_or(FlatActionDecisionSliceErrorV1::InvalidActionReference)?,
        ),
        Zone::Hand => {
            if zone_position(&state.players[object.owner.index()].hand).is_none() {
                return Err(FlatActionDecisionSliceErrorV1::InvalidActionReference);
            }
            let ordinal = known_opponent_hand_canonical_ordinal_v1(
                state,
                actor,
                object.owner,
                object_id,
                object.zone_change_count,
            )
            .ok_or(FlatActionDecisionSliceErrorV1::HiddenActionReference)?;
            (FlatActionObjectGroupV1::KnownOpponentHand, ordinal)
        }
        Zone::Battlefield => {
            let ordinal = zone_position(&state.players[object.controller.index()].battlefield)
                .ok_or(FlatActionDecisionSliceErrorV1::InvalidActionReference)?;
            (
                if object.controller == actor {
                    FlatActionObjectGroupV1::SelfBattlefield
                } else {
                    FlatActionObjectGroupV1::OpponentBattlefield
                },
                ordinal,
            )
        }
        Zone::Graveyard => {
            let ordinal = zone_position(&state.players[object.owner.index()].graveyard)
                .ok_or(FlatActionDecisionSliceErrorV1::InvalidActionReference)?;
            (
                if object.owner == actor {
                    FlatActionObjectGroupV1::SelfGraveyard
                } else {
                    FlatActionObjectGroupV1::OpponentGraveyard
                },
                ordinal,
            )
        }
        Zone::Exile => (
            FlatActionObjectGroupV1::Exile,
            zone_position(&state.exile)
                .ok_or(FlatActionDecisionSliceErrorV1::InvalidActionReference)?,
        ),
        Zone::Stack => (
            FlatActionObjectGroupV1::Stack,
            flat_stack_action_object_ordinal_v4(state, object_id, object.controller)?,
        ),
        Zone::Command => (
            FlatActionObjectGroupV1::Command,
            zone_position(&state.command)
                .ok_or(FlatActionDecisionSliceErrorV1::InvalidActionReference)?,
        ),
        Zone::Library => {
            let knowledge = state.library_knowledge[actor.index()][object.owner.index()]
                .iter()
                .find(|entry| {
                    entry.object == object_id && entry.zone_change_count == object.zone_change_count
                });
            let Some(knowledge) = knowledge else {
                return Err(FlatActionDecisionSliceErrorV1::HiddenActionReference);
            };
            let library_position = usize::try_from(knowledge.position)
                .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?;
            if state.players[object.owner.index()]
                .library
                .get(library_position)
                != Some(&object_id)
            {
                return Err(FlatActionDecisionSliceErrorV1::InvalidActionReference);
            }
            (
                if object.owner == actor {
                    FlatActionObjectGroupV1::KnownSelfLibrary
                } else {
                    FlatActionObjectGroupV1::KnownOpponentLibrary
                },
                library_position,
            )
        }
    };
    // FlatV9 face-down action objects (C/R addendum v3, B41): inside the V9
    // scope an ordinary action object carries the card its actor may see.
    // A face-down object the actor has not looked at shows its projected
    // card, which the reference already carries (checked above), as the
    // scorer's row does; everywhere else the real card stays.
    let card_db_id = if crate::flat_policy_v6::in_v9_scope_v1()
        && object
            .v4
            .face_down_v1
            .is_some_and(|face| face.lookers & (1 << actor.index()) == 0)
    {
        reference.card_db_id
    } else {
        object.card_def
    };
    Ok((
        FlatVisibleActionObjectComponentsV1 {
            card_db_id,
            group,
            actor_visible_ordinal: ordinal,
            owner_relative: flat_relative_seat_v1(owner, actor.into())?,
            controller_relative: flat_relative_seat_v1(controller, actor.into())?,
            zone: flat_zone_v1(object.zone),
            zone_change_count: object.zone_change_count,
        },
        false,
    ))
}

fn flat_visible_action_object_v4(
    state: &crate::state::GameState,
    actor: PlayerId,
    position: u32,
    reference: &CardStableRefV1,
) -> Result<(FlatActionObjectV2, bool), FlatActionDecisionSliceErrorV1> {
    let (fields, position_sensitive) =
        flat_visible_action_object_components_v4(state, actor, position, reference)?;
    Ok((
        FlatActionObjectV2 {
            card_token: flat_card_token_v2(fields.card_db_id),
            group: fields.group,
            actor_visible_ordinal: u16::try_from(fields.actor_visible_ordinal)
                .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?,
            owner_relative: fields.owner_relative,
            controller_relative: fields.controller_relative,
            zone: fields.zone,
            zone_change_count: fields.zone_change_count,
        },
        position_sensitive,
    ))
}

fn observation_extensions_v4(
    session: &FastActorSessionV1,
    actor: PlayerId,
) -> Result<crate::policy_observation_v6::PolicyObservationExtensionsV6, crate::rl::RlContractError>
{
    if session.is_cube_v1() {
        crate::rl::policy_observation_extensions_cube_v1(&session.state, actor)
    } else {
        crate::rl::policy_observation_extensions_v6(&session.state, actor)
    }
}

/// Keep the binding and projection of the decision being checked. The raw
/// menu replaces the live one, so copying its candidates and caches only
/// to discard them can be particularly expensive for trigger permutations.
fn raw_origin_view_v4(
    current: &FastActorCurrentDecisionV1,
    candidates: Vec<CorePolicyActionCandidateV1>,
) -> FastActorCurrentDecisionV1 {
    FastActorCurrentDecisionV1 {
        origin_decision: current.origin_decision.clone(),
        candidates,
        flat_action_cache: None,
        flat_action_cache_error: None,
        flat_action_cache_v2: None,
        flat_action_cache_error_v2: None,
        liliana_projection_v73: current.liliana_projection_v73.clone(),
        ..*current
    }
}

/// `current.candidates` is not always in `origin_decision`'s raw,
/// engine-surfaced shape: `flat_action_v3::prepare_and_build_v3` (run by
/// `advance_to_decision_or_terminal_profiled` for every physical decision in
/// the V3 and CubeV1 modes, regardless of which generation later scores it) calls
/// `flat_action_v3::normalize_candidates` in place on `current.candidates`,
/// which (a) reorders a `Decision::ChooseEffectTargets` menu into
/// decision-local-library canonical (class-ordinal-grouped) order whenever
/// the targets are cards being searched out of a library, and (b) *removes*
/// a `ChooseAttackerInclusion { include: false, .. }` candidate outright
/// when the attacker is goaded/forced, shrinking an `AttackerInclusion`
/// decision's fixed `[exclude, include]` pair down to a single `[include]`
/// entry (see `normalize_candidates`'s `decision_local_library` arm and its
/// goaded-attacker `retain` call). Calling `flat_validate_origin_decision_v1`
/// -- or, for the `AttackerInclusion`/`BlockerInclusion` shape check,
/// `flat_validate_current_binding_header_v1`/
/// `flat_validate_current_decision_relations_v1`'s
/// `let [first, second] = current.candidates.as_slice() else { .. }` -- directly
/// against `current` (as the V3 path never does -- see
/// `flat_action_v3::build_with_extensions`, which validates a freshly
/// re-derived *raw* candidate list instead) spuriously rejects both
/// reordered and filtered cases with `InvalidDecisionRelation`.
///
/// This mirrors `build_with_extensions`'s exact technique instead: re-derive
/// the raw candidate list from `origin_decision` with
/// `core_policy_action_candidates_v5` (this is provably what
/// `current.candidates` held immediately after the decision was surfaced,
/// before any in-place normalization -- `advance_to_decision_or_terminal_profiled`
/// builds it with that exact same call), validate the raw list against both
/// `flat_validate_current_binding_header_v1` and `flat_validate_origin_decision_v1`,
/// then pass that private menu to the same `normalize_owned_candidates`
/// transform used by V3 and require the result to equal `current.candidates`
/// byte-for-byte, exactly as V3 already proves for its own cache.
/// Only the origin and shape proof is repeated here. The actual
/// `(actions, refs, objects)` are still built from
/// `current.candidates` (the real, live decision) below, via
/// `flat_visible_action_object_v4`/`frozen_pending_trigger_semantic_v4`, not
/// from this function's `raw` reconstruction.
fn validate_origin_decision_against_reordered_candidates_v4(
    session: &FastActorSessionV1,
    current: &FastActorCurrentDecisionV1,
    extension: &crate::policy_observation_v6::PolicyObservationExtensionsV6,
) -> Result<(), FlatActionDecisionSliceErrorV1> {
    let raw = crate::rl::core_policy_action_candidates_v5(&current.origin_decision, &session.state)
        .inspect_err(|_error| {
            #[cfg(test)]
            eprintln!("V4 original candidate reconstruction: {_error}");
        })
        .map_err(|_| FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)?;
    let original = raw_origin_view_v4(current, raw);
    flat_validate_current_binding_header_v1(session, &original).inspect_err(|_error| {
        #[cfg(test)]
        eprintln!("V4 reconstructed binding header: {_error:?}");
    })?;
    flat_validate_origin_decision_for_contract_v1(session, &original).inspect_err(|_error| {
        #[cfg(test)]
        eprintln!("V4 reconstructed decision relation: {_error:?}");
    })?;
    let normalized = super::flat_action_v3::normalize_owned_candidates(
        original.candidates,
        extension,
        session,
        &original.origin_decision,
    )?;
    if normalized != current.candidates {
        #[cfg(test)]
        eprintln!(
            "V4 normalized candidate mismatch: reconstructed={}, current={}, first_difference={:?}",
            normalized.len(),
            current.candidates.len(),
            normalized
                .iter()
                .zip(&current.candidates)
                .position(|(a, b)| a != b)
        );
        return Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation);
    }
    Ok(())
}

/// V4 sibling of `flat_action_v3::extension_object` (byte-identical field
/// construction, including the `DecisionLocalLibrary` group's forced
/// `zone_change_count: 0`): builds an action-object row for a reference the
/// caller has already matched against an extension row, rather than an
/// ordinary live zone lookup.
fn extension_object_v4(
    reference: &CardStableRefV1,
    actor: PlayerId,
    group: FlatActionObjectGroupV1,
    ordinal: usize,
) -> Result<FlatActionObjectV2, FlatActionDecisionSliceErrorV1> {
    Ok(FlatActionObjectV2 {
        card_token: flat_card_token_v2(reference.card_db_id),
        group,
        actor_visible_ordinal: u16::try_from(ordinal)
            .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?,
        owner_relative: flat_relative_seat_v1(reference.owner, actor.into())?,
        controller_relative: flat_relative_seat_v1(reference.controller, actor.into())?,
        zone: flat_zone_v1(reference.zone),
        zone_change_count: if group == FlatActionObjectGroupV1::DecisionLocalLibrary {
            0
        } else {
            reference.zone_change_count
        },
    })
}

/// V4 sibling of `flat_action_v3::build_with_extensions`'s per-reference
/// resolution closure: a `decision_local_library` search reveals cards sitting
/// in `Zone::Library`, which `flat_visible_action_object_v4`'s ordinary
/// zone-based lookup can never resolve (a library card has no
/// `library_knowledge` entry precisely because it is privately, decision-
/// locally revealed, not publicly known) -- and a `PendingEffect` historical
/// source must resolve to the `HistoricalPublicSource` group/ordinal the
/// registry (`register_extensions_v4`) assigns it, not whatever ordinary
/// group its live zone happens to imply. Both extension rows are checked
/// first, exactly as the V3 closure does (`historical` restricted to the
/// `Source` role, `library` unconditional on role), falling through to the
/// ordinary [`flat_visible_action_object_v4`] resolution -- which already
/// covers the `PendingTrigger` case via [`pending_trigger_frozen_source_components_v4`]
/// -- for every other reference.
///
/// Also reports whether the resolution was position-sensitive (see
/// [`flat_visible_action_object_components_v4`]'s doc comment): always
/// `false` for both extension-row matches here, since neither the
/// `PendingEffect` row's enumerate-index ordinal nor the
/// `decision_local_library` search-position ordinal depends on `position`
/// at all -- only [`pending_trigger_frozen_source_components_v4`], reached
/// through the ordinary fallback, ever is.
pub(super) fn flat_visible_action_object_extension_aware_v4(
    state: &crate::state::GameState,
    actor: PlayerId,
    position: u32,
    role: FlatActionRefRoleV1,
    reference: &CardStableRefV1,
    extension: &crate::policy_observation_v6::PolicyObservationExtensionsV6,
) -> Result<(FlatActionObjectV2, bool), FlatActionDecisionSliceErrorV1> {
    if role == FlatActionRefRoleV1::Source {
        if let Some((ordinal, _)) =
            extension
                .historical_public_sources
                .iter()
                .enumerate()
                .find(|(_, row)| {
                    row.context
                        == crate::policy_observation_v6::HistoricalSourceContextV6::PendingEffect
                        && row.source == *reference
                })
        {
            return extension_object_v4(
                reference,
                actor,
                FlatActionObjectGroupV1::HistoricalPublicSource,
                ordinal,
            )
            .map(|object| (object, false));
        }
    }
    if let Some(ordinal) = extension
        .decision_local_library
        .as_ref()
        .and_then(|search| {
            search
                .cards
                .iter()
                .position(|card| card.stable == *reference)
        })
    {
        return extension_object_v4(
            reference,
            actor,
            FlatActionObjectGroupV1::DecisionLocalLibrary,
            ordinal,
        )
        .map(|object| (object, false));
    }
    flat_visible_action_object_v4(state, actor, position, reference)
}

impl FastActorSessionV1 {
    /// Evaluation diagnostics for a V4 actor must validate V4 references,
    /// not require a V3 cache that its scorer deliberately does not use.
    pub(crate) fn diagnostic_current_decision_input_v4(
        &self,
        expected: FastActorDecisionV1,
    ) -> Result<
        (
            crate::policy_observation_v6::ObservationV6,
            Vec<ActionSemanticV1>,
        ),
        FlatActionDecisionSliceErrorV1,
    > {
        let (observation, actions, _) =
            self.human_current_decision_input_v4(expected, expected.acting_player)?;
        Ok((observation, actions))
    }

    /// The acting player's V4 observation with the legal menu in the
    /// scorer's frozen-source form (a pending trigger whose source is hidden
    /// names the source's public incarnation, not the relabeled hidden card),
    /// as the V4 search sampler's boundary uses it.
    pub(crate) fn actor_visible_decision_v4(
        &self,
        expected: FastActorDecisionV1,
    ) -> Result<
        (
            crate::policy_observation_v6::ObservationV6,
            Vec<ActionSemanticV1>,
        ),
        FlatActionDecisionSliceErrorV1,
    > {
        let (observation, semantics) = self.diagnostic_current_decision_input_v4(expected)?;
        Ok((
            observation,
            semantics
                .into_iter()
                .map(|x| frozen_pending_trigger_semantic_v4(&self.state, x))
                .collect(),
        ))
    }

    /// The live menu in the frozen-source form of
    /// [`Self::actor_visible_decision_v4`], without validating a V4 slice:
    /// the FlatV9 Python reference reads this form, on decisions only FlatV9
    /// encodes too.
    #[cfg(all(test, feature = "eternal-fixtures"))]
    pub(crate) fn actor_visible_semantics_v9(&self) -> Option<Vec<ActionSemanticV1>> {
        Some(
            self.diagnostic_current_action_semantics()?
                .into_iter()
                .map(|x| frozen_pending_trigger_semantic_v4(&self.state, x))
                .collect(),
        )
    }

    /// Fixed-seat live human input validated by the cache-free V4 encoder.
    /// The private binding follows live indexes and is rederived before submission.
    pub(crate) fn human_current_decision_input_v4(
        &self,
        expected: FastActorDecisionV1,
        human_seat: PlayerSeatV1,
    ) -> Result<
        (
            crate::policy_observation_v6::ObservationV6,
            Vec<ActionSemanticV1>,
            FlatActionDecisionBindingV3,
        ),
        FlatActionDecisionSliceErrorV1,
    > {
        let current = self
            .current
            .as_ref()
            .ok_or(FlatActionDecisionSliceErrorV1::NoCurrentDecision)?;
        flat_validate_expected_decision_v1(self, current, expected)?;
        if PlayerSeatV1::from(current.actor) != human_seat {
            return Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation);
        }
        let count = current.candidates.len();
        let max_refs = count
            .checked_mul(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1)
            .ok_or(FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?
            .max(256);
        let mut actions = vec![FlatActionCoreV1::default(); count];
        let mut refs = vec![FlatActionRefV2::default(); max_refs];
        let mut objects = vec![FlatActionObjectV2::default(); max_refs];
        let slice = self.encode_flat_action_slice_v4(
            expected,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut actions,
                refs: &mut refs,
                objects: &mut objects,
            },
            true,
        )?;
        Ok((
            self.flat_policy_observation_raw_v4(expected)?,
            current
                .candidates
                .iter()
                .map(|candidate| candidate.semantic.clone())
                .collect(),
            slice.binding,
        ))
    }

    /// V4 sibling of `encode_current_flat_action_slice_v3`. Cache-free: it
    /// re-derives `(actions, refs, objects)` every call, using
    /// [`flat_visible_action_object_v4`] in place of
    /// `flat_visible_action_object_v2`, instead of consulting or installing
    /// `current.flat_action_cache_v2` (a V3-mode-gated field this function
    /// never touches). `flat_validate_expected_decision_v1` is reused
    /// unmodified, directly against `current` (it only compares counts and
    /// metadata, never candidate order or arity, so `current.candidates`
    /// already being reordered/filtered by `flat_action_v3::prepare_and_build_v3`
    /// does not affect it). `flat_validate_current_binding_header_v1` and
    /// `flat_validate_origin_decision_v1` are reused too, but never called
    /// directly against `current`: both assume `candidates` is still in
    /// `origin_decision`'s raw, unfiltered, engine-surfaced shape (a fixed
    /// `[exclude, include]` pair for `AttackerInclusion`/`BlockerInclusion`,
    /// raw order for a library-search `ChooseEffectTargets`), which
    /// `prepare_and_build_v3`'s `normalize_candidates` may no longer hold --
    /// it reorders decision-local-library targets, and its goaded-attacker
    /// retain-filter can shrink a forced attacker's menu from 2 candidates to
    /// 1. See [`validate_origin_decision_against_reordered_candidates_v4`],
    ///    which re-derives the raw shape, validates both functions against
    ///    that, then proves the live (possibly reordered/filtered)
    ///    `current.candidates` really is `normalize_candidates`'s output.
    pub(crate) fn encode_current_flat_action_slice_v4(
        &self,
        expected: FastActorDecisionV1,
        buffers: &mut FlatActionDecisionSliceBuffersV2<'_>,
    ) -> Result<FlatActionDecisionSliceV3, FlatActionDecisionSliceErrorV1> {
        self.encode_flat_action_slice_v4(expected, buffers, false)
    }

    fn encode_flat_action_slice_v4(
        &self,
        expected: FastActorDecisionV1,
        buffers: &mut FlatActionDecisionSliceBuffersV2<'_>,
        use_live_order: bool,
    ) -> Result<FlatActionDecisionSliceV3, FlatActionDecisionSliceErrorV1> {
        if self.pauper_london_pending_v1() {
            // The FlatV7 admission of a London pregame decision.
            return self.encode_london_flat_action_slice_v7(expected, buffers);
        }
        let live = self
            .current
            .as_ref()
            .ok_or(FlatActionDecisionSliceErrorV1::NoCurrentDecision)?;
        flat_validate_expected_decision_v1(self, live, expected)?;
        // Outside the V9 scope a CubeV1 decision whose live candidates are
        // exactly what B5 stores is read with the candidates base stored
        // (design v8 B3): B5 may store the V9-compatible order, which the
        // frozen comparison below would otherwise refuse earlier and
        // differently than base did. Any other live list is read as it is,
        // so the comparison checks the live rows execution selects. Staged
        // trigger-order rows have no engine-surfaced raw list and keep their
        // own.
        let frozen = (self.is_cube_v1()
            && !crate::flat_policy_v6::in_v9_scope_v1()
            && !self.validate_trigger_order_next_origin_v1(live)?)
        .then(|| super::flat_action_v3::frozen_prepared_current_v1(self, live))
        .flatten();
        let current = frozen.as_ref().unwrap_or(live);
        let extension = observation_extensions_v4(self, current.actor)
            .inspect_err(|_error| {
                #[cfg(test)]
                eprintln!("V4 current observation extension: {_error}");
            })
            .map_err(|_| FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)?;
        if !self.validate_trigger_order_next_origin_v1(current)? {
            validate_origin_decision_against_reordered_candidates_v4(self, current, &extension)?;
        }
        // The frozen preparation is only selected after proving B5 stored
        // these live candidates. Human submission calls step with a live
        // index, so bind the live rows after the same origin validation.
        let current = if use_live_order { live } else { current };
        let actor: PlayerSeatV1 = current.actor.into();
        let mut actions_out: Vec<FlatActionCoreV1> = Vec::with_capacity(current.candidates.len());
        let mut unindexed_refs: Vec<FlatUnindexedActionRefV2> = Vec::new();
        // See `FlatResolvedActionObjectV4`'s doc comment for the two real
        // defects this dedup/consistency key was widened to fix, and why
        // `position` only joins the "already resolved" match when the
        // EXISTING entry's own resolution was position-sensitive.
        let mut resolved_objects: Vec<FlatResolvedActionObjectV4> = Vec::new();
        for (action_index, candidate) in current.candidates.iter().enumerate() {
            if self.trigger_order_next_row_v1(&candidate.semantic) {
                super::trigger_order_next_v1::validate_trigger_order_next_pair_v1(candidate)?;
            } else {
                flat_validate_semantic_policy_pair_for_contract_v1(self, candidate)?;
            }
            let action_index_u32 = u32::try_from(action_index)
                .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?;
            let ref_start = u32::try_from(unindexed_refs.len())
                .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?;
            let semantic =
                frozen_pending_trigger_semantic_v4(&self.state, candidate.semantic.clone());
            let mut emit_ref = |role: FlatActionRefRoleV1,
                                order_index: u16,
                                associated_order: u16,
                                reference: &CardStableRefV1|
             -> Result<(), FlatActionDecisionSliceErrorV1> {
                let mut position = u32::from(order_index);
                let stack_target =
                    crate::flat_policy_v6::stack_targets_v1::stack_target_record_index_v1(
                        role, &semantic,
                    );
                let (object, position_sensitive) = if let Some(stack_index) = stack_target {
                    // FlatV9 stack-item target (design v8 B17): a nonspell
                    // entry resolves through its own Stack-context record,
                    // and the de-duplication is keyed by the targeted index,
                    // so two entries from one source do not collide.
                    let (ordinal, record) = extension
                        .historical_public_sources
                        .iter()
                        .enumerate()
                        .find(|(_, row)| {
                            row.context
                                == crate::policy_observation_v6::HistoricalSourceContextV6::Stack {
                                    stack_index,
                                }
                        })
                        .ok_or(FlatActionDecisionSliceErrorV1::InvalidActionReference)?;
                    if record.source != *reference {
                        return Err(FlatActionDecisionSliceErrorV1::InvalidActionReference);
                    }
                    position = stack_index;
                    (
                        extension_object_v4(
                            reference,
                            current.actor,
                            FlatActionObjectGroupV1::HistoricalPublicSource,
                            ordinal,
                        )?,
                        true,
                    )
                } else {
                    flat_visible_action_object_extension_aware_v4(
                        &self.state,
                        current.actor,
                        position,
                        role,
                        reference,
                        &extension,
                    )?
                };
                if let Some(previous) = resolved_objects.iter().find(|candidate| {
                    candidate.arena_id == reference.arena_id
                        && candidate.reference == *reference
                        && candidate.position_sensitive == position_sensitive
                        && (!position_sensitive || candidate.position == position)
                        && candidate.object.group == object.group
                }) {
                    if previous.object != object {
                        return Err(FlatActionDecisionSliceErrorV1::InvalidActionReference);
                    }
                } else {
                    if resolved_objects
                        .iter()
                        .any(|candidate| candidate.object.canonical_key() == object.canonical_key())
                    {
                        return Err(FlatActionDecisionSliceErrorV1::DuplicateCanonicalObject);
                    }
                    resolved_objects.push(FlatResolvedActionObjectV4 {
                        arena_id: reference.arena_id,
                        position,
                        reference: reference.clone(),
                        position_sensitive,
                        object,
                    });
                }
                unindexed_refs.push(FlatUnindexedActionRefV2 {
                    action_index: action_index_u32,
                    role,
                    order_index,
                    associated_order,
                    object,
                });
                Ok(())
            };
            let core = if self.trigger_order_next_row_v1(&semantic) {
                super::trigger_order_next_v1::trigger_order_next_flat_core_v1(
                    &semantic,
                    actor,
                    ref_start,
                    &mut emit_ref,
                )?
            } else {
                flat_action_core_and_refs_for_contract_v1(
                    self,
                    &semantic,
                    actor,
                    ref_start,
                    &mut emit_ref,
                )?
            };
            actions_out.push(core);
        }
        resolved_objects.sort_unstable_by_key(|candidate| candidate.object.canonical_key());
        if resolved_objects
            .windows(2)
            .any(|pair| pair[0].object.canonical_key() == pair[1].object.canonical_key())
        {
            return Err(FlatActionDecisionSliceErrorV1::DuplicateCanonicalObject);
        }
        let objects_out: Vec<FlatActionObjectV2> = resolved_objects
            .iter()
            .map(|candidate| candidate.object)
            .collect();
        let mut refs_out: Vec<FlatActionRefV2> = Vec::with_capacity(unindexed_refs.len());
        for reference in unindexed_refs {
            let key = reference.object.canonical_key();
            let object_index = objects_out
                .binary_search_by_key(&key, |candidate| candidate.canonical_key())
                .map_err(|_| FlatActionDecisionSliceErrorV1::InvalidActionReference)?;
            refs_out.push(FlatActionRefV2 {
                action_index: reference.action_index,
                role: reference.role,
                order_index: reference.order_index,
                associated_order: reference.associated_order,
                card_token: reference.object.card_token,
                object_index: u16::try_from(object_index)
                    .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?,
            });
        }
        let action_count_u32 = u32::try_from(actions_out.len())
            .map_err(|_| FlatActionDecisionSliceErrorV1::CheckedIntegerRange)?;
        let commitment =
            flat_action_commitment_from_rows_v2(actor, &actions_out, &refs_out, &objects_out)?;
        let binding = flat_action_binding_v2(self, current, action_count_u32, commitment);

        let (a, r, o) = (actions_out.len(), refs_out.len(), objects_out.len());
        if buffers.actions.len() < a {
            return Err(FlatActionDecisionSliceErrorV1::InsufficientActionCapacity {
                required: a,
                available: buffers.actions.len(),
            });
        }
        if buffers.refs.len() < r {
            return Err(FlatActionDecisionSliceErrorV1::InsufficientRefCapacity {
                required: r,
                available: buffers.refs.len(),
            });
        }
        if buffers.objects.len() < o {
            return Err(FlatActionDecisionSliceErrorV1::InsufficientObjectCapacity {
                required: o,
                available: buffers.objects.len(),
            });
        }
        buffers.actions[..a].copy_from_slice(&actions_out);
        buffers.refs[..r].copy_from_slice(&refs_out);
        buffers.objects[..o].copy_from_slice(&objects_out);
        Ok(FlatActionDecisionSliceV3 {
            binding: FlatActionDecisionBindingV3(binding),
            active_action_count: a as u32,
            active_ref_count: r as u32,
            active_object_count: o as u16,
        })
    }

    /// V4 sibling of `flat_policy_observation_v3`. Deliberately does NOT
    /// call `validated_v3_cache`: that helper's job is to validate and
    /// return the *eagerly built* V3 action-slice cache
    /// (`current.flat_action_cache_v2`), which the session machinery
    /// builds for every V3-mode session regardless of which generation
    /// later consumes it -- and that eager build fails with
    /// `HiddenActionReference` for exactly the hidden-`OrderTriggers`
    /// states this generation exists to handle, since it is produced by
    /// the V3-only `flat_visible_action_object_components_v1`/
    /// `flat_build_action_cache_v2` path. Calling `flat_policy_observation_v3`
    /// from `build_scoring_owned_v4` would therefore fail before ever
    /// reaching this module's own resolver. This function instead performs
    /// only the two validations that do not depend on that cache
    /// (staleness/non-emptiness via
    /// [`flat_validate_current_binding_staleness_v4`], not the full shared
    /// `flat_validate_current_binding_header_v1` -- see that helper's doc
    /// comment for why calling the shared one directly against `current` is
    /// unsafe here too, and
    /// `flat_validate_expected_decision_v1`) and then builds the observation
    /// through the same frozen or CubeV1 route as `flat_policy_observation_v3`.
    /// The observation itself does not depend on the V3 action cache at
    /// all, only `flat_policy_observation_v3`'s own validation gate did.
    /// The full origin-decision/candidate-shape proof is not redone here:
    /// `build_scoring_owned_v4`, the scoring caller, always calls
    /// `encode_current_flat_action_slice_v4` first, which already proved it
    /// (via `validate_origin_decision_against_reordered_candidates_v4`).
    /// This is the observation the V4 scorer family (FlatV4, V7, V8)
    /// encodes, preserving the Pauper cleanup view (#1118) and omitting
    /// the unread per-turn attack count ([`attack_count_v1`], #454).
    pub(crate) fn flat_policy_observation_v4(
        &self,
        expected: FastActorDecisionV1,
    ) -> Result<crate::policy_observation_v6::ObservationV6, FlatActionDecisionSliceErrorV1> {
        let mut observation = self.flat_policy_observation_inner_v4(expected, true)?;
        // FlatV9 (`flat_policy_v6.rs`): only inside its relaxed scope, which
        // clears the attack count itself.
        if crate::flat_policy_v6::relaxed_v1() {
            crate::flat_policy_v6::sanitize_observation_for_encode_v1(
                &self.state,
                &mut observation,
            );
        } else {
            attack_count_v1::omit_unread_attack_count_v1(&mut observation)?;
        }
        Ok(observation)
    }

    /// The shared flat entry's observation, unchanged, for every consumer
    /// that is not a scorer (human adapters, traces, diagnostics).
    pub(crate) fn flat_policy_observation_raw_v4(
        &self,
        expected: FastActorDecisionV1,
    ) -> Result<crate::policy_observation_v6::ObservationV6, FlatActionDecisionSliceErrorV1> {
        self.flat_policy_observation_inner_v4(expected, false)
    }

    fn flat_policy_observation_inner_v4(
        &self,
        expected: FastActorDecisionV1,
        scoring: bool,
    ) -> Result<crate::policy_observation_v6::ObservationV6, FlatActionDecisionSliceErrorV1> {
        let current = self
            .current
            .as_ref()
            .ok_or(FlatActionDecisionSliceErrorV1::NoCurrentDecision)?;
        flat_validate_current_binding_staleness_v4(self, current)?;
        flat_validate_expected_decision_v1(self, current, expected)?;
        let observation = self.observe_validated_flat_decision(current, scoring)?;
        // FlatV9's copy entry (C/R addendum v3 B38): an admitted checkpoint's
        // menu must be exactly the decision recomputed from its choice, for
        // its chooser; anything else refuses as base refused the checkpoint.
        if self.is_cube_v1() && crate::flat_policy_v6::in_v9_scope_v1() {
            if let Some(authority) = crate::flat_policy_v6::copy_entry_authority_v1(&self.state) {
                if !crate::flat_policy_v6::copy_entry_binds_v1(
                    &authority,
                    &current.origin_decision,
                    current.actor,
                ) {
                    return Err(FlatActionDecisionSliceErrorV1::CorruptCurrentBinding);
                }
            }
        }
        Ok(observation)
    }

    /// Recording-only diagnosis (mtg-kernel#380): the first check of the V4
    /// decision input (`human_current_decision_input_v4`: action slice, then
    /// observation) that fails for the live decision, as `<check> <detail>`.
    /// Repeats those checks in their order without changing any state; the
    /// encoder's own result is never replaced by this text.
    pub(crate) fn diagnose_current_decision_input_v4(
        &self,
        expected: FastActorDecisionV1,
    ) -> String {
        let Some(current) = self.current.as_ref() else {
            return "no_current_decision".into();
        };
        if let Err(e) = flat_validate_expected_decision_v1(self, current, expected) {
            return format!("expected_decision {e:?}");
        }
        let extension = match observation_extensions_v4(self, current.actor) {
            Ok(x) => x,
            Err(e) => return format!("extensions {e:?}"),
        };
        let raw = match crate::rl::core_policy_action_candidates_v5(
            &current.origin_decision,
            &self.state,
        ) {
            Ok(x) => x,
            Err(e) => return format!("origin_candidates {e:?}"),
        };
        let original = raw_origin_view_v4(current, raw);
        if let Err(e) = flat_validate_current_binding_header_v1(self, &original) {
            return format!("binding_header {e:?}");
        }
        if let Err(e) = flat_validate_origin_decision_v1(&original, &self.state) {
            return format!("origin_decision {e:?}");
        }
        let fresh = match super::flat_action_v3::normalize_owned_candidates(
            original.candidates,
            &extension,
            self,
            &original.origin_decision,
        ) {
            Ok(rows) => rows,
            Err(e) => return format!("normalize {e:?}"),
        };
        if fresh != current.candidates {
            let live = &current.candidates;
            let i = fresh
                .iter()
                .zip(live)
                .position(|(a, b)| a != b)
                .unwrap_or(fresh.len().min(live.len()));
            return format!(
                "normalized_differs fresh={} live={} at {i}: fresh {:?} live {:?}",
                fresh.len(),
                live.len(),
                fresh.get(i).map(|c| &c.semantic),
                live.get(i).map(|c| &c.semantic)
            );
        }
        let actor: PlayerSeatV1 = current.actor.into();
        for (i, candidate) in current.candidates.iter().enumerate() {
            if let Err(e) = flat_validate_semantic_policy_pair_v1(candidate) {
                return format!("semantic_pair {e:?} at {i}: {:?}", candidate.semantic);
            }
            let semantic =
                frozen_pending_trigger_semantic_v4(&self.state, candidate.semantic.clone());
            let mut failed = None;
            let core = flat_action_core_and_refs_mode_v1(
                &semantic,
                actor,
                0,
                self.is_cube_v1(),
                |role, order_index, _, reference| {
                    flat_visible_action_object_extension_aware_v4(
                        &self.state,
                        current.actor,
                        u32::from(order_index),
                        role,
                        reference,
                        &extension,
                    )
                    .map(|_| ())
                    .inspect_err(|_| failed = Some((role, reference.clone())))
                },
            );
            if let Err(e) = core {
                return match failed {
                    Some((role, reference)) => format!(
                        "action_ref {e:?} at {i} role {role:?} ref {reference:?}: {semantic:?}"
                    ),
                    None => format!("action_core {e:?} at {i}: {semantic:?}"),
                };
            }
        }
        if let Err(e) = self.flat_policy_observation_raw_v4(expected) {
            return format!("observation {e:?}");
        }
        "unlocated (the per-reference checks pass; a cross-action check failed)".into()
    }
}

/// The staleness/non-emptiness half of the shared
/// `flat_validate_current_binding_header_v1` (`rl_session.rs`), without its
/// `flat_validate_current_decision_relations_v1` call: that call's
/// `AttackerInclusion`/`BlockerInclusion` arm requires `current.candidates`
/// to still be the origin's raw, unfiltered `[exclude, include]` pair, which
/// does not hold once `flat_action_v3::prepare_and_build_v3`'s
/// goaded-attacker retain-filter has shrunk it to a single forced `include`
/// candidate (the same class of problem
/// `validate_origin_decision_against_reordered_candidates_v4` fixes for the
/// action slice). [`flat_policy_observation_v4`] never needs that relations
/// proof redone (its only caller already ran it, successfully, through the
/// action slice first), only proof that `current` is still the session's
/// live, bound, non-empty decision.
fn flat_validate_current_binding_staleness_v4(
    session: &FastActorSessionV1,
    current: &FastActorCurrentDecisionV1,
) -> Result<(), FlatActionDecisionSliceErrorV1> {
    if current.environment_revision != session.environment_revision
        || current.bound_policy_step_count != session.policy_step_count
        || current.bound_physical_decision_count != session.physical_decision_count
    {
        return Err(FlatActionDecisionSliceErrorV1::CorruptCurrentBinding);
    }
    if current.candidates.is_empty() {
        return Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation);
    }
    Ok(())
}

/// Builds `count` distinct same-controller (`PlayerId::P0`), untargeted
/// (`TargetSpec::None`, needing zero targets, so `Decision::OrderTriggers`
/// is the very next decision -- `engine::drain_pending_triggers_or_decide`
/// surfaces `OrderTriggers` for any `group_len >= 2` regardless of target
/// shape), unordered pending triggers, each with a distinct physical source
/// object, then moves every one of those sources into P0's library exactly
/// like `shuffle_trigger_source_into_library_v1` does for a single source
/// (removed from the battlefield, zone bumped, no `library_knowledge`
/// entry) -- so all `count` positions are simultaneously hidden. `count`
/// must be at least 2 (`Decision::OrderTriggers` requires a same-controller
/// group of 2 or more).
///
/// Test-only. Re-exported as `crate::rl_session::hidden_order_triggers_state_v1`.
#[cfg(test)]
pub(crate) fn hidden_order_triggers_state_v1(
    count: usize,
) -> (crate::state::GameState, Vec<ObjectId>) {
    use crate::card_def::TargetSpec;
    use crate::effect::EffectOp;
    use crate::policy_observation_v6::tests::{put, ready_state};
    use crate::state::AbilitySourceContractV4;
    use crate::trigger::PendingTrigger;

    assert!(
        count >= 2,
        "Decision::OrderTriggers needs a group of 2 or more"
    );
    let mut state = ready_state();
    let mut sources = Vec::with_capacity(count);
    for _ in 0..count {
        let object = put(&mut state, PlayerId::P0, "Myr Enforcer", Zone::Battlefield);
        let contract = AbilitySourceContractV4::capture(&state, object);
        state.engine.pending_triggers.push(PendingTrigger {
            controller: PlayerId::P0,
            source: object,
            granted_by: None,
            effect: EffectOp::Sequence(vec![]),
            is_madness_offer: false,
            kicked: false,
            target_spec: TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(contract),
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
        sources.push(object);
    }
    for &object in &sources {
        state.players[PlayerId::P0.index()]
            .battlefield
            .retain(|&id| id != object);
        {
            let live = state.objects.get_mut(object);
            assert_eq!(live.zone, Zone::Battlefield);
            live.zone = Zone::Library;
            live.zone_change_count += 1;
            live.v4
                .reset_for_zone_change(live.card_def, Zone::Library, state.turn);
            live.controller = live.owner;
            live.tapped = false;
            live.summoning_sick = false;
            live.damage = 0;
            live.counters = Default::default();
            live.plotted_turn = None;
        }
        state.players[PlayerId::P0.index()].library.push(object);
        assert!(
            state.library_knowledge[PlayerId::P0.index()][PlayerId::P0.index()]
                .iter()
                .all(|entry| entry.object != object)
        );
    }
    (state, sources)
}

/// Adversarial-review fixture: one physical permanent with two abilities
/// that both trigger off the same event, giving two `PendingTrigger`
/// entries with the identical `source` `ObjectId` (and, once shuffled, the
/// identical live `zone_change_count` too) -- the exact scenario the
/// arena-id-based resolution bug applied to. Both positions are
/// simultaneously hidden. `Decision::OrderTriggers` is the active decision
/// (group_len 2).
///
/// Test-only. Re-exported as `crate::rl_session::hidden_order_triggers_shared_source_state_v1`.
#[cfg(test)]
pub(crate) fn hidden_order_triggers_shared_source_state_v1() -> (crate::state::GameState, ObjectId)
{
    use crate::card_def::TargetSpec;
    use crate::effect::EffectOp;
    use crate::policy_observation_v6::tests::{put, ready_state};
    use crate::state::AbilitySourceContractV4;
    use crate::trigger::PendingTrigger;

    let mut state = ready_state();
    let object = put(&mut state, PlayerId::P0, "Myr Enforcer", Zone::Battlefield);
    let contract = AbilitySourceContractV4::capture(&state, object);
    for _ in 0..2 {
        state.engine.pending_triggers.push(PendingTrigger {
            controller: PlayerId::P0,
            source: object,
            granted_by: None,
            effect: EffectOp::Sequence(vec![]),
            is_madness_offer: false,
            kicked: false,
            target_spec: TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(contract),
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
    }
    state.players[PlayerId::P0.index()]
        .battlefield
        .retain(|&id| id != object);
    {
        let live = state.objects.get_mut(object);
        assert_eq!(live.zone, Zone::Battlefield);
        live.zone = Zone::Library;
        live.zone_change_count += 1;
    }
    state.players[PlayerId::P0.index()].library.push(object);
    assert!(
        state.library_knowledge[PlayerId::P0.index()][PlayerId::P0.index()]
            .iter()
            .all(|entry| entry.object != object)
    );
    (state, object)
}

/// Campaign-001 block-1 regression fixture: a card that is itself a spell
/// on the stack simultaneously sources a `TriggerCondition::CastSelf`/
/// `home_zone: Zone::Stack` triggered ability of its own (Writhing
/// Chrysalis's cast trigger shape, `trigger.rs`'s
/// `WRITHING_CHRYSALIS_TRIGGERS`, the only card using it at the time of
/// this fix), so `state.stack` holds two entries with the identical
/// physical `source`: the spell itself (`StackItemKind::Spell`, pushed
/// first, so its ordinal is 0) and its own cast trigger
/// (`StackItemKind::TriggeredAbility`, pushed second). Mechanically
/// identical to real gameplay's shape (a real game reached it: campaign-001
/// block 1, seed 3157112932801185221, Terror vs Wildfire, step 155,
/// Terror's own `Counterspell` choosing its only legal target) without
/// depending on that real game or its policy weights, matching this
/// module's existing `*_shared_source_state_v1` fixtures' idiom.
///
/// Test-only. Re-exported as
/// `crate::rl_session::spell_and_own_cast_trigger_shared_source_state_v1`.
#[cfg(test)]
pub(crate) fn spell_and_own_cast_trigger_shared_source_state_v1(
) -> (crate::state::GameState, ObjectId) {
    use crate::policy_observation_v6::tests::{put, ready_state};
    use crate::state::{StackItem, StackItemKind, StackStateV4};

    let mut state = ready_state();
    let object = put(
        &mut state,
        PlayerId::P0,
        "Writhing Chrysalis",
        Zone::Battlefield,
    );
    state.players[PlayerId::P0.index()]
        .battlefield
        .retain(|&id| id != object);
    {
        let live = state.objects.get_mut(object);
        assert_eq!(live.zone, Zone::Battlefield);
        live.zone = Zone::Stack;
        live.zone_change_count += 1;
    }
    let stack_item = |kind, inline_effect| StackItem {
        kind,
        source: object,
        controller: PlayerId::P0,
        targets: Vec::new(),
        is_copy: false,
        inline_effect,
        discarded: Vec::new(),
        is_flashback: false,
        mode_chosen: 0,
        madness_offer: false,
        kicked: false,
        v4: StackStateV4::default(),
    };
    state.stack.push(stack_item(StackItemKind::Spell, None));
    state.stack.push(stack_item(
        StackItemKind::TriggeredAbility,
        Some(crate::effect::EffectOp::Sequence(Vec::new())),
    ));
    (state, object)
}

/// Burst-2 regression fixture (defect 2, `DuplicateCanonicalObject`):
/// [`hidden_order_triggers_shared_source_state_v1`] minus the final
/// shuffle-into-library step, so the one shared physical source stays
/// VISIBLE on the battlefield instead of hidden. Both `pending_sources`
/// positions must therefore resolve through the position-INSENSITIVE
/// ordinary zone lookup (`pending_trigger_hidden_source_v1` is false for a
/// visible object, so `pending_trigger_frozen_source_components_v4` never
/// fires for either position), landing on the byte-identical
/// `SelfBattlefield` row for both -- real gameplay's actual shape (two
/// simultaneous triggers off one still-battlefield permanent is a common,
/// unremarkable board state, unlike the hidden case above).
///
/// Test-only. Re-exported as `crate::rl_session::visible_order_triggers_shared_source_state_v1`.
#[cfg(test)]
pub(crate) fn visible_order_triggers_shared_source_state_v1() -> (crate::state::GameState, ObjectId)
{
    visible_order_triggers_shared_source_state_v1_with("Myr Enforcer")
}

#[cfg(test)]
fn visible_order_triggers_shared_source_state_v1_with(
    source_name: &str,
) -> (crate::state::GameState, ObjectId) {
    use crate::card_def::TargetSpec;
    use crate::effect::EffectOp;
    use crate::policy_observation_v6::tests::{put, ready_state};
    use crate::state::AbilitySourceContractV4;
    use crate::trigger::PendingTrigger;

    let mut state = ready_state();
    let object = put(&mut state, PlayerId::P0, source_name, Zone::Battlefield);
    let contract = AbilitySourceContractV4::capture(&state, object);
    for _ in 0..2 {
        state.engine.pending_triggers.push(PendingTrigger {
            controller: PlayerId::P0,
            source: object,
            granted_by: None,
            effect: EffectOp::Sequence(vec![]),
            is_madness_offer: false,
            kicked: false,
            target_spec: TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(contract),
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
    }
    (state, object)
}

/// Regression fixture for the fg-b `InvalidActionReference` fault (V4
/// self-play, Wildfire vs Affinity, step 219): two `Decision::OrderTriggers`
/// positions share one source, a token that left the battlefield before the
/// triggers were placed and then ceased to exist (111.8/704.5d). In the real
/// game two Black Mage's Rods were attached to one Hero token; casting
/// Reckoner's Bargain triggered both granted abilities, and the token died
/// before the triggers were placed. `cease_to_exist` removes the token
/// from its zone list but keeps its object record (zone `Graveyard`), so
/// the live `card_ref` in each candidate names an object no zone holds.
///
/// Test-only. Re-exported as
/// `crate::rl_session::ceased_token_order_triggers_shared_source_state_v1`.
#[cfg(test)]
pub(crate) fn ceased_token_order_triggers_shared_source_state_v1(
) -> (crate::state::GameState, ObjectId) {
    let (mut state, object) = visible_order_triggers_shared_source_state_v1_with("Hero Token");
    state.players[PlayerId::P0.index()]
        .battlefield
        .retain(|&id| id != object);
    {
        let live = state.objects.get_mut(object);
        assert_eq!(live.zone, Zone::Battlefield);
        live.zone = Zone::Graveyard;
        live.zone_change_count += 1;
    }
    state.players[PlayerId::P0.index()].graveyard.push(object);
    assert!(crate::event::cease_to_exist(&mut state, object));
    let live = state.objects.try_get(object).expect("record survives");
    assert_eq!(live.zone, Zone::Graveyard);
    assert!(!state.players[PlayerId::P0.index()]
        .graveyard
        .contains(&object));
    (state, object)
}

#[cfg(all(test, feature = "limited-fdn-fixtures"))]
fn choose_trigger_mode_fixture_card_name_v1() -> &'static str {
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    {
        "Wardens of the Cycle"
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    {
        "Tranquil Frillback"
    }
}

#[cfg(all(test, feature = "limited-fdn-fixtures"))]
fn choose_trigger_mode_fixture_effect_v1(card_def: u16) -> crate::effect::EffectOp {
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    {
        (crate::trigger::triggers_for(card_def)[0].effect)()
    }
    #[cfg(feature = "standard-magezero-fixtures")]
    {
        let _ = card_def;
        crate::standard_creature_choices_v1::frillback_marker(1)
    }
}

/// Modal triggered-ability fixture (#674) across Limited (`Wardens of the Cycle`)
/// and Standard/Eternal (`Tranquil Frillback`) card registries. Both fixtures
/// retain at least two untargeted (`TargetSpec::None`) mode choices after the
/// trigger source ceases to exist (`cease_to_exist`) or is shuffled into a
/// library (`shuffle_trigger_source_into_library_v1`), without depending on
/// protection color-LKI departure events for targeted modes.
#[cfg(all(test, feature = "limited-fdn-fixtures"))]
pub(crate) fn choose_trigger_mode_fixture_state_v1() -> (crate::state::GameState, ObjectId) {
    use crate::card_def::TargetSpec;
    use crate::engine::{self, Decision};
    use crate::policy_observation_v6::tests::{put, ready_state};
    use crate::state::AbilitySourceContractV4;
    use crate::trigger::PendingTrigger;

    let mut state = ready_state();
    let source_card = put(
        &mut state,
        PlayerId::P0,
        choose_trigger_mode_fixture_card_name_v1(),
        Zone::Battlefield,
    );
    let contract = AbilitySourceContractV4::capture(&state, source_card);
    let effect = choose_trigger_mode_fixture_effect_v1(contract.card_def);
    state.engine.pending_triggers.push(PendingTrigger {
        controller: PlayerId::P0,
        source: source_card,
        granted_by: None,
        effect,
        is_madness_offer: false,
        kicked: false,
        target_spec: TargetSpec::None,
        targets: Vec::new(),
        target_contracts: Vec::new(),
        placement_ordered: false,
        source_contract: Some(contract),
        optional_additional_cost_paid: None,
        paid_cost_refs: Vec::new(),
    });
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseTriggerMode {
            player: PlayerId::P0,
            source,
            ref legal_modes,
            ..
        } if source == source_card && legal_modes.len() >= 2
    ));
    (state, source_card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Decision;
    use crate::rl_session::{
        avenging_hunter_undercity_arena_choose_targets_state_v1, goaded_attacker_fixture_state_v3,
        shuffle_trigger_source_into_library_v1,
    };

    fn expected(session: &FastActorSessionV1) -> FastActorDecisionV1 {
        match session.current_response() {
            FastActorResponseV1::Decision(decision) => decision,
            _ => panic!("fixture must have an active decision"),
        }
    }

    fn try_encoded_v4(
        session: &FastActorSessionV1,
    ) -> Result<(FlatActionDecisionSliceV3, Vec<FlatActionObjectV2>), FlatActionDecisionSliceErrorV1>
    {
        // Sized from the decision's own legal_action_count rather than a
        // fixed constant: `Decision::OrderTriggers` for `count` pending
        // triggers has `count!` candidate permutations (5040 for the
        // `FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1` ceiling of 7), each
        // needing its own action-core row and up to `count` refs/objects.
        let action_count = usize::try_from(expected(session).legal_action_count).unwrap();
        let max_refs = action_count
            .checked_mul(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1)
            .unwrap()
            .max(256);
        let mut actions = vec![FlatActionCoreV1::default(); action_count.max(1)];
        let mut refs = vec![FlatActionRefV2::default(); max_refs];
        let mut objects = vec![FlatActionObjectV2::default(); max_refs];
        let result = session.encode_current_flat_action_slice_v4(
            expected(session),
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut actions,
                refs: &mut refs,
                objects: &mut objects,
            },
        )?;
        objects.truncate(usize::from(result.active_object_count));
        Ok((result, objects))
    }

    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    impl FastActorSessionV1 {
        /// Distinguish a legacy observation refusal from an action binding
        /// error before the scoring adapter folds both into the same error.
        pub(crate) fn assert_crystal_observation_refusal_v4(&self) {
            try_encoded_v4(self).expect("the live action slice is still valid");
            let current = self.current.as_ref().unwrap();
            assert!(crate::engine::ordinary_cleanup_v1::pauper_scoring_view(&self.state).is_none());
            let Err(error) = crate::rl::observe_policy_v6_unhashed_for_flat_policy(
                &self.state,
                &self.surface,
                current.actor,
                self.policy_step_count,
                current.physical_decision_id,
                current.substep_index,
                current.substep_count,
            ) else {
                panic!("the legacy observation must refuse the equipment trigger");
            };
            assert_eq!(
                error.0,
                "Crystal requires its selected public/Human successor"
            );
        }
    }

    fn encoded_v4(
        session: &FastActorSessionV1,
    ) -> (FlatActionDecisionSliceV3, Vec<FlatActionObjectV2>) {
        try_encoded_v4(session).unwrap()
    }

    #[cfg(any(
        feature = "eternal-fixtures",
        all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        )
    ))]
    mod cube_v1 {
        // The Cube-card fixtures need the eternal registry; the FDN-only build
        // compiles just the removed-family refusal matrix.
        #![cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code, unused_imports))]
        use super::*;
        use crate::engine::Action;
        use crate::event::{propose_and_commit, ProposedEvent};
        use crate::flat_policy_v2::{
            FlatCompletedDungeonV2, FlatContextPathElementV2, FlatEffectSubtypeChangeV2,
            FlatObjectAbilityUseV2, FlatObjectCoreV2, FlatObjectGoadV2, FlatObjectSubtypeV2,
            FlatRelationV2, FlatScorerActionCoreV2, FlatScorerActionRefV2,
            FlatScoringOwnedBuffersV2,
        };
        use crate::flat_policy_v4::FlatDecisionEncoderV4;
        use crate::ids::ObjectId;
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::rl::ActionSemanticV1;
        use crate::rl_session::pauper_london_v1::PauperMulliganModeV1;
        use crate::state::{GameState, ObjectLinkV4, Target, TriggerUseV1, Zone};
        use crate::surface::{SurfaceAction, SurfaceDecision};

        #[derive(Debug, Default, PartialEq)]
        struct CubeScoringRows {
            objects: Vec<FlatObjectCoreV2>,
            relations: Vec<FlatRelationV2>,
            object_subtypes: Vec<FlatObjectSubtypeV2>,
            ability_uses: Vec<FlatObjectAbilityUseV2>,
            goads: Vec<FlatObjectGoadV2>,
            completed_dungeons: Vec<FlatCompletedDungeonV2>,
            effect_subtype_changes: Vec<FlatEffectSubtypeChangeV2>,
            context_path_elements: Vec<FlatContextPathElementV2>,
            actions: Vec<FlatScorerActionCoreV2>,
            action_refs: Vec<FlatScorerActionRefV2>,
        }

        impl CubeScoringRows {
            fn buffers(&mut self) -> FlatScoringOwnedBuffersV2<'_> {
                FlatScoringOwnedBuffersV2 {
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
                }
            }
        }

        /// Limited schema 6 (`rl::canonical_effect_rows_v1` on the CubeV1
        /// extension) offers the CubeV1 fast session's rows, row for row.
        fn assert_schema_6_rows_match(session: &FastActorSessionV1) {
            let json =
                crate::rl_session::RlEpisodeSessionV1::from_fast_session_with_effect_rows_for_test(
                    session, true,
                );
            let crate::rl_session::RlSessionResponseV1::Decision(decision) =
                json.current_response()
            else {
                panic!("schema 6 must present the same decision");
            };
            let rows: Vec<ActionSemanticV1> = decision
                .legal_actions
                .iter()
                .map(|action| action.semantic.clone())
                .collect();
            assert_eq!(rows, session.diagnostic_current_action_semantics().unwrap());
        }

        fn assert_full_v4_scoring(session: &FastActorSessionV1) {
            let decision = expected(session);
            let actor = session.current.as_ref().unwrap().actor;
            let observation = session.flat_policy_observation_v4(decision).unwrap();
            let extensions =
                crate::rl::policy_observation_extensions_cube_v1(session.game_state(), actor)
                    .unwrap();
            assert_eq!(observation.extensions, extensions);

            let mut rows = CubeScoringRows::default();
            let scored = session
                .encode_current_flat_scoring_decision_owned_v4(
                    decision,
                    &mut FlatDecisionEncoderV4::default(),
                    &mut rows.buffers(),
                )
                .unwrap();
            assert_eq!(
                scored.binding.0.legal_action_count,
                decision.legal_action_count
            );
            assert_eq!(
                rows.actions.len(),
                usize::try_from(decision.legal_action_count).unwrap()
            );
            assert!(!rows.objects.is_empty());
        }

        fn planeswalker_state(actor: PlayerId) -> (GameState, crate::ids::ObjectId) {
            let mut state = ready_state_for(actor);
            state.active_player = actor;
            state.priority_player = actor;
            let walker = put(&mut state, actor, "Jace, the Mind Sculptor", Zone::Hand);
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(walker, Zone::Battlefield),
            );
            assert_eq!(crate::planeswalker_v1::loyalty(&state, walker), Some(3));
            (state, walker)
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_planeswalker_encodes_every_action_for_both_seats_and_v3_still_refuses() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let (state, walker) = planeswalker_state(actor);
                let cube = FastActorSessionV1::from_cube_v1_fixture_state(state.clone());
                let decision = match cube.current_response() {
                    FastActorResponseV1::Decision(decision) => decision,
                    FastActorResponseV1::Terminal(terminal) => panic!(
                        "Cube planeswalker halted for {actor:?}: {}",
                        terminal.terminal_reason
                    ),
                };
                assert_eq!(decision.acting_player, actor.into());
                assert!(decision.legal_action_count > 1);
                assert!(cube.current.as_ref().unwrap().candidates.iter().any(
                    |candidate| matches!(
                        &candidate.semantic,
                        ActionSemanticV1::ActivateAbility { source, .. }
                            if source.arena_id == walker.0
                    )
                ));
                let (slice, _) = try_encoded_v4(&cube).unwrap();
                assert_eq!(slice.active_action_count, decision.legal_action_count);
                cube.flat_policy_observation_v4(decision).unwrap();
                assert_full_v4_scoring(&cube);

                let frozen = FastActorSessionV1::from_v3_fixture_state(state);
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                ));
            }
        }

        /// `actor` has cast Vampiric Tutor and both players passed: its
        /// search ("Search your library for a card") is the pending choice,
        /// over a library none of whose cards the actor has seen before.
        fn vampiric_tutor_search_state(actor: PlayerId) -> (GameState, Vec<crate::ids::ObjectId>) {
            vampiric_tutor_search_state_ordered(actor, false)
        }

        /// As [`vampiric_tutor_search_state`]; `swap` exchanges the library
        /// positions of the first two (unseen, distinct) cards.
        fn vampiric_tutor_search_state_ordered(
            actor: PlayerId,
            swap: bool,
        ) -> (GameState, Vec<crate::ids::ObjectId>) {
            let mut state = ready_state_for(actor);
            state.active_player = actor;
            state.priority_player = actor;
            let library: Vec<_> = ["Lightning Bolt", "Sol Ring", "Island", "Lightning Bolt"]
                .into_iter()
                .map(|name| put(&mut state, actor, name, Zone::Library))
                .collect();
            if swap {
                state.players[actor.index()].library.swap(0, 1);
            }
            resolve_vampiric_tutor_search(&mut state, actor);
            assert!(state.library_knowledge[actor.index()][actor.index()].is_empty());
            (state, library)
        }

        fn resolve_vampiric_tutor_search(state: &mut GameState, actor: PlayerId) {
            use crate::engine::{advance_until_decision, Decision};
            let tutor = put(state, actor, "Vampiric Tutor", Zone::Hand);
            state.players[actor.index()].mana_pool[crate::mana::ManaColor::B.pool_index()] += 1;
            crate::engine::issue_and_step_for_test(state, Action::CastSpell(tutor)).unwrap();
            for _ in 0..16 {
                match advance_until_decision(state) {
                    Decision::ChooseEffectTargets { player, .. } => {
                        assert_eq!(player, actor);
                        return;
                    }
                    Decision::CastSpellOrPass { .. } => {
                        crate::engine::issue_and_step_for_test(state, Action::Pass).unwrap()
                    }
                    other => panic!("Vampiric Tutor fixture reached {other:?}"),
                }
            }
            panic!("Vampiric Tutor never reached its search");
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_tutor_search_encodes_its_library_for_the_chooser_only_and_v3_still_refuses() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let (state, library) = vampiric_tutor_search_state(actor);
                // The frozen route has no row for these library cards.
                let frozen_extensions =
                    crate::rl::policy_observation_extensions_v6(&state, actor).unwrap();
                assert_eq!(frozen_extensions.decision_local_library, None);
                let frozen = FastActorSessionV1::from_v3_fixture_state(state.clone());
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::HiddenActionReference)
                ));

                let cube = FastActorSessionV1::from_cube_v1_fixture_state(state.clone());
                let decision = expected(&cube);
                assert_eq!(decision.acting_player, actor.into());
                let search = crate::rl::policy_observation_extensions_cube_v1(&state, actor)
                    .unwrap()
                    .decision_local_library
                    .expect("the chooser sees the cards they search");
                assert_eq!(search.chooser, actor.into());
                assert_eq!(search.library_owner, actor.into());
                let mut searched: Vec<u32> = search
                    .cards
                    .iter()
                    .map(|card| card.stable.arena_id)
                    .collect();
                searched.sort_unstable();
                let mut cards: Vec<u32> = library.iter().map(|id| id.0).collect();
                cards.sort_unstable();
                assert_eq!(searched, cards);
                // The opponent's view of the same state gains nothing.
                assert_eq!(
                    crate::rl::policy_observation_extensions_cube_v1(&state, actor.opponent())
                        .unwrap()
                        .decision_local_library,
                    None
                );

                let (slice, objects) = try_encoded_v4(&cube).unwrap();
                assert_eq!(slice.active_action_count, decision.legal_action_count);
                assert_eq!(
                    objects
                        .iter()
                        .filter(|row| row.group == FlatActionObjectGroupV1::DecisionLocalLibrary)
                        .count(),
                    library.len()
                );
                cube.flat_policy_observation_v4(decision).unwrap();
                assert_full_v4_scoring(&cube);
                assert_schema_6_rows_match(&cube);

                // The chosen card goes through the binding: it leaves the
                // search and the spell finishes resolving.
                let mut cube = cube;
                let chosen = match &cube.current.as_ref().unwrap().candidates[0].semantic {
                    ActionSemanticV1::ChooseEffectTarget {
                        target: crate::rl::TargetRefV1::Object { object },
                        ..
                    } => object.arena_id,
                    other => panic!("first candidate is {other:?}"),
                };
                cube.step(decision.episode_id, decision.step, 0).unwrap();
                assert!(cube.state.engine.pending_effect.is_none());
                let top = *cube.state.players[actor.index()].library.first().unwrap();
                assert_eq!(top.0, chosen);
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn issue1764_urzas_saga_keeps_only_the_selected_mox_visible_outside_cube() {
            use crate::engine::{advance_until_decision, step, Decision};
            for actor in [PlayerId::P0, PlayerId::P1] {
                let mut game = ready_state_for(actor);
                game.step = crate::state::Step::Draw;
                let saga = put(&mut game, actor, "Urza's Saga", Zone::Battlefield);
                game.objects.get_mut(saga).counters.lore = 2;
                let land = put(&mut game, actor, "Forest", Zone::Hand);
                put(&mut game, actor, "Island", Zone::Library);
                let mox = put(&mut game, actor, "Mox Diamond", Zone::Library);
                for _ in 0..18 {
                    let action = match advance_until_decision(&mut game) {
                        Decision::CastSpellOrPass { .. } => Action::Pass,
                        Decision::ChooseEffectTargets { legal_targets, .. }
                            if legal_targets.contains(&Target::Object(mox)) =>
                        {
                            Action::ChooseEffectTarget(Target::Object(mox))
                        }
                        Decision::ChooseEffectTargets {
                            can_finish: true, ..
                        } => Action::FinishEffectSelection,
                        Decision::ChooseEffectOption {
                            source,
                            option_count: 2,
                            ..
                        } if source == mox => break,
                        other => panic!("unexpected chapter III decision {other:?}"),
                    };
                    step(&mut game, action).unwrap();
                }
                let loaded = serde_json::from_slice(&serde_json::to_vec(&game).unwrap()).unwrap();
                for state in [game, loaded] {
                    let session = FastActorSessionV1::from_v3_fixture_state(state);
                    assert!(!session.is_cube_v1());
                    let d = expected(&session);
                    let (_, objects) = try_encoded_v4(&session).unwrap();
                    assert_eq!(d.legal_action_count, 2);
                    assert!(objects
                        .iter()
                        .any(|row| row.group == FlatActionObjectGroupV1::DecisionLocalLibrary));
                    let state = session.game_state();
                    let ext = crate::rl::policy_observation_extensions_v6(state, actor).unwrap();
                    assert_eq!(
                        session.flat_policy_observation_v4(d).unwrap().extensions,
                        ext
                    );
                    let library = ext.decision_local_library.unwrap();
                    assert_eq!(library.chooser, actor.into());
                    assert_eq!(library.library_owner, actor.into());
                    assert_eq!(library.cards.len(), 1);
                    assert_eq!(
                        library.cards[0].stable,
                        crate::rl::card_ref(state, mox).unwrap()
                    );
                    assert!(
                        crate::rl::policy_observation_extensions_v6(state, actor.opponent())
                            .unwrap()
                            .decision_local_library
                            .is_none()
                    );
                    assert_eq!(scored_rows(&session).actions.len(), 2);
                    for index in [0, 1] {
                        let mut branch = session.clone();
                        branch.step(d.episode_id, d.step, index).unwrap();
                        let objects = &branch.game_state().objects;
                        assert_eq!(
                            objects.get(mox).zone,
                            if index == 0 {
                                Zone::Graveyard
                            } else {
                                Zone::Battlefield
                            }
                        );
                        assert_eq!(
                            objects.get(land).zone,
                            if index == 0 {
                                Zone::Hand
                            } else {
                                Zone::Graveyard
                            }
                        );
                    }
                }
            }
        }

        fn scored_rows(session: &FastActorSessionV1) -> CubeScoringRows {
            let mut rows = CubeScoringRows::default();
            session
                .encode_current_flat_scoring_decision_owned_v4(
                    expected(session),
                    &mut FlatDecisionEncoderV4::default(),
                    &mut rows.buffers(),
                )
                .unwrap();
            rows
        }

        /// The chooser's view of a search is positionless: swapping two
        /// unseen library cards changes neither the observation (including
        /// the pending choice's legal-target order) nor the scorer rows.
        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_tutor_search_inputs_do_not_reveal_library_order() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let sessions = [false, true].map(|swap| {
                    let (state, _) = vampiric_tutor_search_state_ordered(actor, swap);
                    FastActorSessionV1::from_cube_v1_fixture_state(state)
                });
                assert_ne!(
                    sessions[0].state.players[actor.index()].library,
                    sessions[1].state.players[actor.index()].library
                );
                let observations = sessions.each_ref().map(|session| {
                    session
                        .flat_policy_observation_v4(expected(session))
                        .unwrap()
                });
                assert_eq!(observations[0], observations[1]);
                assert_eq!(
                    sessions[0].current.as_ref().unwrap().candidates,
                    sessions[1].current.as_ref().unwrap().candidates
                );
                assert_eq!(scored_rows(&sessions[0]), scored_rows(&sessions[1]));
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_tutor_known_and_unknown_copies_keep_their_tensor_rows_after_relabeling() {
            use crate::flat_policy_v2::FlatScoringDecisionViewV2;
            use crate::flat_policy_v4::FlatScoringDecisionViewV4;
            use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;
            use crate::native_flat_tensorizer_v8::NativeFlatTensorizerV8;

            for actor in [PlayerId::P0, PlayerId::P1] {
                let mut seed = ready_state_for(actor);
                let island0 = put(&mut seed, actor, "Island", Zone::Library);
                let lightning = put(&mut seed, actor, "Lightning Bolt", Zone::Library);
                let island1 = put(&mut seed, actor, "Island", Zone::Library);
                // The known Island stays at the same visible position. Only
                // its private ID and the hidden slots around it change.
                let tensors = [
                    [lightning, island0, island1],
                    [lightning, island1, island0],
                    [island1, island0, lightning],
                ]
                .map(|library| {
                    let mut state = seed.clone();
                    state.players[actor.index()].library = library.to_vec();
                    state.reveal_library_position(actor, actor, 1);
                    resolve_vampiric_tutor_search(&mut state, actor);
                    let session = FastActorSessionV1::from_cube_v1_fixture_state(state);
                    let mut rows = CubeScoringRows::default();
                    let decision = session
                        .encode_current_flat_scoring_decision_owned_v4(
                            expected(&session),
                            &mut FlatDecisionEncoderV4::default(),
                            &mut rows.buffers(),
                        )
                        .unwrap();
                    let view = FlatScoringDecisionViewV4::new(
                        FlatScoringDecisionViewV2::new(
                            &decision.globals,
                            &rows.objects,
                            &rows.relations,
                            &rows.object_subtypes,
                            &rows.ability_uses,
                            &rows.goads,
                            &rows.completed_dungeons,
                            &rows.effect_subtype_changes,
                            &rows.context_path_elements,
                            &rows.actions,
                            &rows.action_refs,
                        ),
                        &decision.extensions,
                    );
                    let mut tensor = NativeFlatDecisionTensorV2::default();
                    let mut pairing = Vec::new();
                    NativeFlatTensorizerV8::default()
                        .fill(view, &mut tensor, &mut pairing)
                        .unwrap();
                    assert!(tensor.action_ref_node_indices.len() >= library.len());
                    (tensor, pairing)
                });
                assert_eq!(tensors[0], tensors[1]);
                assert_eq!(tensors[0], tensors[2]);
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_portent_keeps_its_ordered_look_out_of_positionless_search() {
            use crate::engine::{advance_until_decision, Decision};

            let actor = PlayerId::P0;
            let mut state = ready_state_for(actor);
            for name in ["Lightning Bolt", "Island", "Sol Ring"] {
                put(&mut state, actor, name, Zone::Library);
            }
            let portent = put(&mut state, actor, "Portent", Zone::Hand);
            state.players[actor.index()].mana_pool[crate::mana::ManaColor::U.pool_index()] = 1;
            crate::engine::issue_and_step_for_test(&mut state, Action::CastSpell(portent)).unwrap();
            let mut found = false;
            for _ in 0..16 {
                match advance_until_decision(&mut state) {
                    Decision::ChooseTargets { .. } => crate::engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(Target::Player(actor)),
                    )
                    .unwrap(),
                    Decision::CastSpellOrPass { .. } => {
                        crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                    }
                    Decision::ChooseEffectTargets { player, .. } => {
                        assert_eq!(player, actor);
                        found = true;
                        break;
                    }
                    other => panic!("Portent fixture reached {other:?}"),
                }
            }
            assert!(found);
            let Some(crate::effect::PendingEffectChoice::SelectTargets {
                purpose: crate::effect::EffectTargetSelectionPurpose::EternalV1 { choice },
                ..
            }) = state
                .engine
                .pending_effect
                .as_ref()
                .unwrap()
                .choice
                .as_ref()
            else {
                panic!("Portent lost its ordered library choice");
            };
            assert!(
                choice.library_search(),
                "the chooser can see the looked-at cards"
            );
            assert!(!choice.cube_positionless_library_search_v1());
            assert!(
                crate::rl::policy_observation_extensions_cube_v1(&state, actor)
                    .unwrap()
                    .decision_local_library
                    .is_none()
            );
        }

        /// Thassa's Oracle looks at the top cards without searching: even
        /// with its look knowledge removed, CubeV1 grants no decision-local
        /// library, so the decision refuses exactly as the frozen route does.
        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_non_search_library_choice_gains_no_decision_local_library() {
            use crate::engine::{advance_until_decision, Action, Decision};
            for actor in [PlayerId::P0, PlayerId::P1] {
                let mut state = ready_state_for(actor);
                state.active_player = actor;
                state.priority_player = actor;
                for name in ["Island", "Sol Ring", "Brainstorm", "Island"] {
                    put(&mut state, actor, name, Zone::Library);
                }
                let oracle = put(&mut state, actor, "Thassa's Oracle", Zone::Hand);
                state.players[actor.index()].mana_pool[crate::mana::ManaColor::U.pool_index()] += 2;
                crate::engine::issue_and_step_for_test(&mut state, Action::CastSpell(oracle))
                    .unwrap();
                let mut reached = false;
                for _ in 0..32 {
                    match advance_until_decision(&mut state) {
                        Decision::ChooseEffectTargets { player, .. } => {
                            assert_eq!(player, actor);
                            reached = true;
                            break;
                        }
                        Decision::CastSpellOrPass { .. } => {
                            crate::engine::issue_and_step_for_test(&mut state, Action::Pass)
                                .unwrap()
                        }
                        Decision::OrderTriggers { pending, .. } => {
                            crate::engine::issue_and_step_for_test(
                                &mut state,
                                Action::OrderTriggers((0..pending.len()).collect()),
                            )
                            .unwrap()
                        }
                        other => panic!("Thassa's Oracle fixture reached {other:?}"),
                    }
                }
                assert!(reached, "Thassa's Oracle never offered its look");
                assert!(matches!(
                    &state.engine.pending_effect.as_ref().unwrap().choice,
                    Some(crate::effect::PendingEffectChoice::SelectTargets {
                        purpose: crate::effect::EffectTargetSelectionPurpose::EternalV1 { choice },
                        ..
                    }) if !choice.library_search()
                ));
                for observer in 0..2 {
                    state.library_knowledge[observer][actor.index()].clear();
                }
                assert_eq!(
                    crate::rl::policy_observation_extensions_cube_v1(&state, actor)
                        .unwrap()
                        .decision_local_library,
                    None
                );
                let cube = FastActorSessionV1::from_cube_v1_fixture_state(state.clone());
                let frozen = FastActorSessionV1::from_v3_fixture_state(state);
                assert!(matches!(
                    try_encoded_v4(&cube),
                    Err(FlatActionDecisionSliceErrorV1::HiddenActionReference)
                ));
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::HiddenActionReference)
                ));
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_doomsday_pile_keeps_public_graveyard_rows_after_its_library_and_v3_still_refuses() {
            use crate::engine::{advance_until_decision, Action, Decision};
            for actor in [PlayerId::P0, PlayerId::P1] {
                let mut state = ready_state_for(actor);
                state.active_player = actor;
                state.priority_player = actor;
                for name in ["Island", "Sol Ring", "Brainstorm", "Island"] {
                    put(&mut state, actor, name, Zone::Library);
                }
                let graveyard: Vec<_> = ["Lightning Bolt", "Dark Ritual"]
                    .into_iter()
                    .map(|name| put(&mut state, actor, name, Zone::Graveyard))
                    .collect();
                let doomsday = put(&mut state, actor, "Doomsday", Zone::Hand);
                state.players[actor.index()].mana_pool[crate::mana::ManaColor::B.pool_index()] += 3;
                crate::engine::issue_and_step_for_test(&mut state, Action::CastSpell(doomsday))
                    .unwrap();
                loop {
                    match advance_until_decision(&mut state) {
                        Decision::ChooseEffectTargets { player, .. } => {
                            assert_eq!(player, actor);
                            break;
                        }
                        Decision::CastSpellOrPass { .. } => {
                            crate::engine::issue_and_step_for_test(&mut state, Action::Pass)
                                .unwrap()
                        }
                        other => panic!("Doomsday fixture reached {other:?}"),
                    }
                }
                let frozen = FastActorSessionV1::from_v3_fixture_state(state.clone());
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::HiddenActionReference)
                ));

                let cube = FastActorSessionV1::from_cube_v1_fixture_state(state.clone());
                let search = crate::rl::policy_observation_extensions_cube_v1(&state, actor)
                    .unwrap()
                    .decision_local_library
                    .unwrap();
                assert_eq!(search.cards.len(), 4);
                assert!(search
                    .cards
                    .iter()
                    .all(|card| card.stable.zone == Zone::Library));
                let zones: Vec<Zone> = cube
                    .current
                    .as_ref()
                    .unwrap()
                    .candidates
                    .iter()
                    .map(|candidate| match &candidate.semantic {
                        ActionSemanticV1::ChooseEffectTarget {
                            target: crate::rl::TargetRefV1::Object { object },
                            ..
                        } => object.zone,
                        other => panic!("Doomsday candidate {other:?}"),
                    })
                    .collect();
                assert_eq!(
                    zones,
                    [[Zone::Library; 4].as_slice(), &[Zone::Graveyard; 2]].concat()
                );
                let graveyard_order: Vec<u32> = cube.current.as_ref().unwrap().candidates[4..]
                    .iter()
                    .map(|candidate| match &candidate.semantic {
                        ActionSemanticV1::ChooseEffectTarget {
                            target: crate::rl::TargetRefV1::Object { object },
                            ..
                        } => object.arena_id,
                        _ => unreachable!(),
                    })
                    .collect();
                assert_eq!(graveyard_order, [graveyard[0].0, graveyard[1].0]);
                let (slice, _) = try_encoded_v4(&cube).unwrap();
                assert_eq!(
                    slice.active_action_count,
                    expected(&cube).legal_action_count
                );
                assert_full_v4_scoring(&cube);
                assert_schema_6_rows_match(&cube);

                // Pick the second Island, then a graveyard card, then the
                // first offered card three times. Every intermediate decision
                // keeps the selected prefix, encodes on both the V3 cache and
                // V4 slice, and scores; the pile ends in pick order.
                let target_id = |session: &FastActorSessionV1, index: usize| match &session
                    .current
                    .as_ref()
                    .unwrap()
                    .candidates[index]
                    .semantic
                {
                    ActionSemanticV1::ChooseEffectTarget {
                        target: crate::rl::TargetRefV1::Object { object },
                        ..
                    } => object.clone(),
                    other => panic!("Doomsday candidate {other:?}"),
                };
                let mut cube = cube;
                let mut picks = Vec::new();
                for pick in 0..5 {
                    let count = cube.current.as_ref().unwrap().candidates.len();
                    let index = match pick {
                        0 => (0..count)
                            .filter(|&index| {
                                let object = target_id(&cube, index);
                                object.zone == Zone::Library
                                    && cube
                                        .state
                                        .objects
                                        .get(crate::ids::ObjectId(object.arena_id))
                                        .name
                                        == "Island"
                            })
                            .nth(1)
                            .expect("two Islands in the pile"),
                        1 => (0..count)
                            .find(|&index| target_id(&cube, index).zone == Zone::Graveyard)
                            .unwrap(),
                        _ => 0,
                    };
                    picks.push(target_id(&cube, index).arena_id);
                    let decision = expected(&cube);
                    cube.step(
                        decision.episode_id,
                        decision.step,
                        u32::try_from(index).unwrap(),
                    )
                    .unwrap();
                    if pick < 4 {
                        let decision = expected(&cube);
                        let search =
                            crate::rl::policy_observation_extensions_cube_v1(&cube.state, actor)
                                .unwrap()
                                .decision_local_library
                                .expect("the pile is still decision-local");
                        assert!(picks
                            .iter()
                            .filter(|&&pick| {
                                cube.state.objects.get(crate::ids::ObjectId(pick)).zone
                                    == Zone::Library
                            })
                            .all(|&pick| search
                                .cards
                                .iter()
                                .any(|card| card.stable.arena_id == pick)));
                        cube.flat_policy_observation_v3(decision).unwrap();
                        try_encoded_v4(&cube).unwrap();
                        assert_full_v4_scoring(&cube);
                    }
                }
                assert!(cube.state.engine.pending_effect.is_none());
                let pile: Vec<u32> = cube.state.players[actor.index()]
                    .library
                    .iter()
                    .map(|id| id.0)
                    .collect();
                assert_eq!(pile, picks);
            }
        }

        /// Scores the session's decision and fills the FlatV7 tensors the
        /// Cube trainer consumes. The in-game V7 fill must equal both V4
        /// fills (the scratch tensorizer and the allocating one the stack
        /// scorer uses).
        fn v7_tensors(
            session: &FastActorSessionV1,
        ) -> Result<
            crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2,
            crate::native_flat_tensorizer_v2::NativeFlatTensorErrorV2,
        > {
            v7_tensors_edited(session, |_| {})
        }

        /// [`v7_tensors`] after `edit` rewrites the scored action rows.
        fn v7_tensors_edited(
            session: &FastActorSessionV1,
            edit: impl FnOnce(&mut [FlatScorerActionCoreV2]),
        ) -> Result<
            crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2,
            crate::native_flat_tensorizer_v2::NativeFlatTensorErrorV2,
        > {
            let mut rows = CubeScoringRows::default();
            let decision = session
                .encode_current_flat_scoring_decision_owned_v4(
                    expected(session),
                    &mut FlatDecisionEncoderV4::default(),
                    &mut rows.buffers(),
                )
                .unwrap();
            assert_eq!(
                decision.extensions.cube_flat_action_v1,
                session.is_cube_v1()
            );
            edit(&mut rows.actions);
            let view = crate::flat_policy_v4::FlatScoringDecisionViewV4::new(
                crate::flat_policy_v2::FlatScoringDecisionViewV2::new(
                    &decision.globals,
                    &rows.objects,
                    &rows.relations,
                    &rows.object_subtypes,
                    &rows.ability_uses,
                    &rows.goads,
                    &rows.completed_dungeons,
                    &rows.effect_subtype_changes,
                    &rows.context_path_elements,
                    &rows.actions,
                    &rows.action_refs,
                ),
                &decision.extensions,
            );
            let mut tensors =
                crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2::default();
            let v7 = crate::native_flat_tensorizer_v7::NativeFlatTensorizerV7::default()
                .fill(view, &mut tensors);
            let allocating =
                crate::native_flat_tensorizer_v2::fill_native_flat_decision_tensors_v4(view);
            let mut scratch_v4 =
                crate::native_flat_tensorizer_v4::NativeFlatDecisionTensorV4::default();
            let scratch = crate::native_flat_tensorizer_v4::NativeFlatTensorizerV4::default()
                .fill(view, &mut scratch_v4);
            assert_eq!(
                v7.is_ok(),
                allocating.is_ok(),
                "V7 and allocating V4 fills disagree"
            );
            assert_eq!(
                v7.is_ok(),
                scratch.is_ok(),
                "V7 and scratch V4 fills disagree"
            );
            v7?;
            assert_eq!(allocating.unwrap(), tensors);
            assert_eq!(scratch_v4.common, tensors);
            Ok(tensors)
        }

        /// Passes and answers with the first legal choice until `stop`
        /// accepts the engine's next decision.
        fn drive_until(
            state: &mut GameState,
            mut stop: impl FnMut(&crate::engine::Decision) -> bool,
        ) -> crate::engine::Decision {
            use crate::engine::{advance_until_decision, Action, CastMode, Decision};
            for _ in 0..64 {
                let decision = advance_until_decision(state);
                if stop(&decision) {
                    return decision;
                }
                let action = match decision {
                    Decision::CastSpellOrPass { .. } => Action::Pass,
                    Decision::ChooseCastMode { options, .. } => Action::ChooseCastMode(
                        *options
                            .iter()
                            .find(|mode| **mode == CastMode::Alternative)
                            .unwrap_or(&options[0]),
                    ),
                    Decision::ChooseTargets { legal_targets, .. } => {
                        Action::ChooseTarget(legal_targets[0])
                    }
                    Decision::ChooseEffectTargets { legal_targets, .. } => {
                        Action::ChooseEffectTarget(legal_targets[0])
                    }
                    other => panic!("fixture reached {other:?}"),
                };
                crate::engine::issue_and_step_for_test(state, action).unwrap();
            }
            panic!("fixture never reached its decision");
        }

        /// Mox Diamond enters with no land card in its controller's hand: its
        /// entry choice has the single option "put it into the graveyard".
        fn lone_mox_diamond_state(actor: PlayerId) -> (GameState, crate::ids::ObjectId) {
            let mut state = ready_state_for(actor);
            state.active_player = actor;
            state.priority_player = actor;
            let mox = put(&mut state, actor, "Mox Diamond", Zone::Hand);
            crate::engine::issue_and_step_for_test(
                &mut state,
                crate::engine::Action::CastSpell(mox),
            )
            .unwrap();
            let decision = drive_until(&mut state, |decision| {
                matches!(decision, crate::engine::Decision::ChooseEffectOption { .. })
            });
            assert!(matches!(
                decision,
                crate::engine::Decision::ChooseEffectOption { player, source, option_count: 1 }
                    if player == actor && source == mox
            ));
            (state, mox)
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_single_option_mox_diamond_choice_encodes_applies_and_v3_still_refuses() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let (state, mox) = lone_mox_diamond_state(actor);
                let frozen = FastActorSessionV1::from_v3_fixture_state(state.clone());
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedLegalAction)
                ));

                let mut cube = FastActorSessionV1::from_cube_v1_fixture_state(state);
                let decision = expected(&cube);
                assert_eq!(decision.acting_player, actor.into());
                assert_eq!(decision.legal_action_count, 1);
                let (slice, _) = try_encoded_v4(&cube).unwrap();
                assert_eq!(slice.active_action_count, 1);
                assert_full_v4_scoring(&cube);
                assert_schema_6_rows_match(&cube);
                let tensors = v7_tensors(&cube).unwrap();
                assert_eq!(tensors.action_features.len(), 195);
                cube.step(decision.episode_id, decision.step, 0).unwrap();
                assert_eq!(cube.state.objects.get(mox).zone, Zone::Graveyard);
            }
        }

        /// `actor` casts Subtlety for its evoke cost with no mana: the cost
        /// asks which blue card to exile from hand.
        fn evoke_pitch_state(actor: PlayerId) -> GameState {
            let mut state = ready_state_for(actor);
            state.active_player = actor;
            state.priority_player = actor;
            let subtlety = put(&mut state, actor, "Subtlety", Zone::Hand);
            put(&mut state, actor, "Brainstorm", Zone::Hand);
            put(&mut state, actor, "Counterspell", Zone::Hand);
            crate::engine::issue_and_step_for_test(
                &mut state,
                crate::engine::Action::CastSpell(subtlety),
            )
            .unwrap();
            let decision = drive_until(&mut state, |decision| {
                matches!(decision, crate::engine::Decision::ChooseCostTargets { .. })
            });
            assert!(matches!(
                decision,
                crate::engine::Decision::ChooseCostTargets {
                    player,
                    cost_kind: crate::engine::CostKind::ExileFromHandV1,
                    ..
                } if player == actor
            ));
            state
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_exile_from_hand_cost_tensorizes_with_its_own_name_and_v3_still_refuses() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let state = evoke_pitch_state(actor);
                let frozen = FastActorSessionV1::from_v3_fixture_state(state.clone());
                try_encoded_v4(&frozen).unwrap();
                assert!(matches!(
                    v7_tensors(&frozen),
                    Err(crate::native_flat_tensorizer_v2::NativeFlatTensorErrorV2::InvalidActionRange)
                ));

                let mut cube = FastActorSessionV1::from_cube_v1_fixture_state(state);
                let decision = expected(&cube);
                assert_eq!(decision.legal_action_count, 2);
                assert_full_v4_scoring(&cube);
                assert_schema_6_rows_match(&cube);
                let tensors = v7_tensors(&cube).unwrap();
                // No frozen cost slot is set for the new kind.
                for row in tensors.action_features.chunks_exact(195) {
                    assert!(row[85..96].iter().all(|&value| value == 0.0));
                }
                let exiled = cube.state.players[actor.index()].hand.len();
                cube.step(decision.episode_id, decision.step, 0).unwrap();
                assert_eq!(cube.state.players[actor.index()].hand.len(), exiled - 1);
            }
        }

        /// Agatha's Soul Cauldron has exiled Devoted Druid and put its +1/+1
        /// counter on `actor`'s Elvish Mystic, which now has the Druid's
        /// activated abilities.
        fn cauldron_grant_state(actor: PlayerId) -> (GameState, crate::ids::ObjectId) {
            use crate::engine::{Action, Decision};
            use crate::state::Target;
            let mut state = ready_state_for(actor);
            state.active_player = actor;
            state.priority_player = actor;
            let cauldron = put(
                &mut state,
                actor,
                "Agatha's Soul Cauldron",
                Zone::Battlefield,
            );
            let mystic = put(&mut state, actor, "Elvish Mystic", Zone::Battlefield);
            let druid = put(
                &mut state,
                actor.opponent(),
                "Devoted Druid",
                Zone::Graveyard,
            );
            crate::engine::issue_and_step_for_test(
                &mut state,
                Action::ActivateAbility(cauldron, 0),
            )
            .unwrap();
            let mut wanted = [Target::Object(druid), Target::Object(mystic)].into_iter();
            for _ in 0..40 {
                match crate::engine::advance_until_decision(&mut state) {
                    Decision::ChooseTargets { .. } => crate::engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseTarget(wanted.next().unwrap()),
                    )
                    .unwrap(),
                    Decision::ChooseEffectTargets { .. } => crate::engine::issue_and_step_for_test(
                        &mut state,
                        Action::ChooseEffectTarget(wanted.next().unwrap()),
                    )
                    .unwrap(),
                    Decision::CastSpellOrPass { .. }
                        if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
                    {
                        break
                    }
                    Decision::CastSpellOrPass { .. } => {
                        crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                    }
                    other => panic!("Cauldron fixture reached {other:?}"),
                }
            }
            assert_eq!(state.objects.get(druid).zone, Zone::Exile);
            assert_eq!(state.objects.get(mystic).counters.plus1_plus1, 1);
            state.active_player = actor;
            state.priority_player = actor;
            state.objects.get_mut(mystic).tapped = true;
            (state, mystic)
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn replaced_mana_tap_refuses_the_whole_frozen_and_cube_decision() {
            use crate::engine::ReplacedManaAbilityV1::Printed;
            use crate::mana::ManaColor;

            for actor in [PlayerId::P0, PlayerId::P1] {
                for (replacement, name, spell) in [
                    ("Contamination", "Geothermal Crevice", "Dark Ritual"),
                    ("Damping Sphere", "Phyrexian Tower", "Sol Ring"),
                ] {
                    let mut state = ready_state_for(actor);
                    let land = put(&mut state, actor, name, Zone::Battlefield);
                    put(&mut state, actor, replacement, Zone::Battlefield);
                    put(&mut state, actor, spell, Zone::Hand);
                    let victim = (name == "Phyrexian Tower")
                        .then(|| put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield));
                    let extra =
                        Action::ActivateReplacedManaAbilityV1(land, Printed(ManaColor::B), victim);
                    for session in [
                        FastActorSessionV1::from_v3_fixture_state(state.clone()),
                        FastActorSessionV1::from_cube_v1_fixture_state(state),
                    ] {
                        let current = session.current.as_ref().unwrap();
                        let row = |action| {
                            let wanted = PolicyActionV5::Surface(SurfaceAction::Action(action));
                            current
                                .candidates
                                .iter()
                                .find(|c| c.policy_action == wanted)
                                .unwrap()
                        };
                        let free = row(Action::ActivateManaAbility(land));
                        let sacrifice = row(extra.clone());
                        assert_ne!(free.semantic, sacrifice.semantic);
                        assert_eq!(
                            flat_validate_semantic_policy_pair_for_contract_v1(&session, sacrifice),
                            Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                        );
                        assert_eq!(
                            flat_validate_origin_decision_for_contract_v1(&session, current),
                            Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                        );
                        assert!(v3_slice(&session).is_err());
                        assert!(try_encoded_v4(&session).is_err());
                    }
                }
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_land_type_tap_and_paid_tap_bind_different_rows_on_both_seats() {
            use crate::mana::ManaColor;

            for actor in [PlayerId::P0, PlayerId::P1] {
                let mut state = ready_state_for(actor);
                let land = put(&mut state, actor, "Mana Confluence", Zone::Battlefield);
                put(
                    &mut state,
                    actor.opponent(),
                    "Yavimaya, Cradle of Growth",
                    Zone::Battlefield,
                );
                put(
                    &mut state,
                    actor.opponent(),
                    "Urborg, Tomb of Yawgmoth",
                    Zone::Battlefield,
                );
                put(&mut state, actor, "Veil of Summer", Zone::Hand);
                put(&mut state, actor, "Dark Ritual", Zone::Hand);
                let frozen = FastActorSessionV1::from_v3_fixture_state(state.clone());
                assert!(v3_slice(&frozen).is_err());
                assert!(try_encoded_v4(&frozen).is_err());

                let cube = FastActorSessionV1::from_cube_v1_fixture_state(state);
                let current = cube.current.as_ref().unwrap();
                assert_eq!(current.actor, actor);
                let (slice, actions, refs, objects) = v3_slice(&cube).unwrap();
                assert_full_v4_scoring(&cube);
                let tensors = v7_tensors(&cube).unwrap();
                let index = |action: Action| {
                    let target = PolicyActionV5::Surface(SurfaceAction::Action(action));
                    current
                        .candidates
                        .iter()
                        .position(|candidate| candidate.policy_action == target)
                        .unwrap()
                };
                for (color, code) in [(ManaColor::G, 5u8), (ManaColor::B, 3)] {
                    let paid = index(Action::ActivateManaAbilityChoice(land, color));
                    let free = index(Action::ActivateLandTypeManaV1(land, color));
                    let features = |i: usize| &tensors.action_features[i * 195..(i + 1) * 195];
                    assert_ne!(&features(free)[99..], &features(paid)[99..]);
                    for (i, marker) in [(paid, 0), (free, 1)] {
                        let row = &actions[i];
                        assert_eq!(row.kind, FlatActionKindV1::ActivateManaAbility);
                        assert_eq!(
                            (row.mana_choice, row.number, row.ref_len),
                            (code, marker, 1)
                        );
                        let source = &refs[row.ref_start as usize];
                        assert_eq!(source.role, FlatActionRefRoleV1::Source);
                        assert_eq!(
                            objects[usize::from(source.object_index)].controller_relative,
                            0
                        );
                        assert_eq!(features(i)[66], if marker == 0 { 0.0 } else { 1.0 / 16.0 });
                        assert_eq!(features(i)[70], 1.0);
                        assert_eq!(features(i)[70 + usize::from(code)], 1.0);
                        let mut played = cube.clone();
                        played
                            .consume_current_flat_action_slice_v3(
                                slice.binding,
                                u32::try_from(i).unwrap(),
                            )
                            .unwrap();
                        assert!(played.state.objects.get(land).tapped);
                        let player = &played.state.players[actor.index()];
                        assert_eq!(player.mana_pool[color.pool_index()], 1);
                        assert_eq!(
                            player.life,
                            cube.state.players[actor.index()].life - i32::from(i == paid)
                        );
                    }
                    let mut swapped = current.clone();
                    swapped.candidates[free].policy_action =
                        current.candidates[paid].policy_action.clone();
                    assert_eq!(
                        flat_validate_semantic_policy_pair_for_contract_v1(
                            &cube,
                            &swapped.candidates[free]
                        ),
                        Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
                    );
                    assert_eq!(
                        flat_validate_origin_decision_for_contract_v1(&cube, &swapped),
                        Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
                    );
                    for invalid in [0, 6, 7] {
                        assert!(
                            v7_tensors_edited(&cube, |rows| rows[free].mana_choice = invalid)
                                .is_err()
                        );
                    }
                    assert!(v7_tensors_edited(&cube, |rows| rows[free].number = 2).is_err());
                }
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_granted_ability_tensorizes_its_donor_and_v3_still_refuses() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let (state, mystic) = cauldron_grant_state(actor);
                let frozen = FastActorSessionV1::from_v3_fixture_state(state.clone());
                try_encoded_v4(&frozen).unwrap();
                assert!(matches!(
                    v7_tensors(&frozen),
                    Err(crate::native_flat_tensorizer_v2::NativeFlatTensorErrorV2::ActionReferenceShape)
                ));

                let mut cube = FastActorSessionV1::from_cube_v1_fixture_state(state);
                let decision = expected(&cube);
                let granted = cube
                    .current
                    .as_ref()
                    .unwrap()
                    .candidates
                    .iter()
                    .position(|candidate| {
                        matches!(
                            &candidate.semantic,
                            ActionSemanticV1::ActivateAbility {
                                source,
                                granted_ability: crate::rl::GrantedAbilityPublicV1(Some(_)),
                                ..
                            } if source.arena_id == mystic.0
                        )
                    })
                    .expect("the Mystic has a granted activated ability");
                assert_full_v4_scoring(&cube);
                assert_schema_6_rows_match(&cube);
                let tensors = v7_tensors(&cube).unwrap();
                assert_eq!(
                    tensors.action_features.len(),
                    195 * usize::try_from(decision.legal_action_count).unwrap()
                );
                // The granted row's references are the source (role 0), then
                // the donor (role 2), with their own card tokens.
                let granted_refs: Vec<usize> = tensors
                    .action_ref_action_indices
                    .iter()
                    .enumerate()
                    .filter(|(_, &index)| usize::try_from(index).unwrap() == granted)
                    .map(|(position, _)| position)
                    .collect();
                assert_eq!(granted_refs.len(), 2);
                let (source_ref, donor_ref) = (granted_refs[0], granted_refs[1]);
                let role = |position: usize| {
                    tensors.action_ref_features[position * 25..position * 25 + 10]
                        .iter()
                        .position(|&value| value == 1.0)
                        .unwrap()
                };
                assert_eq!((role(source_ref), role(donor_ref)), (0, 2));
                let donor = match &cube.current.as_ref().unwrap().candidates[granted].semantic {
                    ActionSemanticV1::ActivateAbility {
                        granted_ability: crate::rl::GrantedAbilityPublicV1(Some((donor, _))),
                        ..
                    } => donor.clone(),
                    _ => unreachable!(),
                };
                assert_eq!(
                    tensors.action_ref_card_ids[source_ref],
                    i64::from(flat_card_token_v2(cube.state.objects.get(mystic).card_def))
                );
                assert_eq!(
                    tensors.action_ref_card_ids[donor_ref],
                    i64::from(flat_card_token_v2(donor.card_db_id))
                );
                // Malformed local and granted indices are refused.
                for edit in [
                    (|row: &mut FlatScorerActionCoreV2| row.number = -1)
                        as fn(&mut FlatScorerActionCoreV2),
                    |row| row.number = 65_536,
                    |row| row.ability_index = 0,
                    |row| row.ability_index = u8::MAX,
                ] {
                    assert!(matches!(
                        v7_tensors_edited(&cube, |actions| edit(&mut actions[granted])),
                        Err(crate::native_flat_tensorizer_v2::NativeFlatTensorErrorV2::InvalidActionRange)
                    ));
                }
                cube.step(
                    decision.episode_id,
                    decision.step,
                    u32::try_from(granted).unwrap(),
                )
                .unwrap();
            }
        }

        /// Dragon's Rage Channeler with delirium has active typed combat rules.
        fn combat_static_state(actor: PlayerId) -> GameState {
            let mut state = ready_state_for(actor);
            state.active_player = actor;
            state.priority_player = actor;
            put(
                &mut state,
                actor,
                "Dragon's Rage Channeler",
                Zone::Battlefield,
            );
            for name in ["Island", "Lightning Bolt", "Sol Ring", "Birds of Paradise"] {
                put(&mut state, actor, name, Zone::Graveyard);
            }
            state
        }

        const TRIGGER_USE_CARD: &str = "Enduring Innocence";

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_combat_statics_and_trigger_uses_encode_and_v3_still_refuses() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let combat = combat_static_state(actor);
                assert!(crate::combat_static_rules_v1::requires_successor(&combat));
                let cube = FastActorSessionV1::from_cube_v1_fixture_state(combat.clone());
                let (slice, _) = try_encoded_v4(&cube).unwrap();
                assert_eq!(
                    slice.active_action_count,
                    expected(&cube).legal_action_count
                );
                cube.flat_policy_observation_v4(expected(&cube)).unwrap();
                assert_full_v4_scoring(&cube);
                let frozen = FastActorSessionV1::from_v3_fixture_state(combat);
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                ));

                let mut triggers = ready_state_for(actor);
                triggers.active_player = actor;
                triggers.priority_player = actor;
                let source = put(&mut triggers, actor, TRIGGER_USE_CARD, Zone::Battlefield);
                triggers.trigger_uses_v1 = Some(vec![TriggerUseV1 {
                    source: ObjectLinkV4 {
                        object: source,
                        zone_change_count: triggers.objects.get(source).zone_change_count,
                    },
                    ability_index: 0,
                    turn: triggers.turn_key_v1(),
                    active_player: actor,
                    uses: 1,
                }]);
                let cube = FastActorSessionV1::from_cube_v1_fixture_state(triggers.clone());
                let (slice, _) = try_encoded_v4(&cube).unwrap();
                assert_eq!(
                    slice.active_action_count,
                    expected(&cube).legal_action_count
                );
                cube.flat_policy_observation_v4(expected(&cube)).unwrap();
                assert_full_v4_scoring(&cube);
                let frozen = FastActorSessionV1::from_v3_fixture_state(triggers);
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                ));
            }
        }

        /// `actor` controls two untapped Myr Enforcers in their first main
        /// phase; the opponent controls a resolved Jace, the Mind Sculptor.
        fn attack_target_state(actor: PlayerId) -> (GameState, [ObjectId; 2], ObjectId) {
            let mut state = ready_state_for(actor);
            state.active_player = actor;
            state.priority_player = actor;
            let attackers = [
                put(&mut state, actor, "Myr Enforcer", Zone::Battlefield),
                put(&mut state, actor, "Myr Enforcer", Zone::Battlefield),
            ];
            let walker = put(
                &mut state,
                actor.opponent(),
                "Jace, the Mind Sculptor",
                Zone::Hand,
            );
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(walker, Zone::Battlefield),
            );
            assert_eq!(crate::planeswalker_v1::loyalty(&state, walker), Some(3));
            (state, attackers, walker)
        }

        fn attack_target_menu(session: &FastActorSessionV1) -> Option<ObjectId> {
            let current = session.current.as_ref()?;
            match &current.origin_decision {
                PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                    Decision::ChooseAttackTarget { attacker, .. },
                )) => Some(*attacker),
                _ => None,
            }
        }

        /// Plays the real session forward (passing priority and including
        /// both attackers) until the engine's 508.1b attack-target prompt.
        fn drive_to_attack_target(session: &mut FastActorSessionV1, attackers: [ObjectId; 2]) {
            for _ in 0..64 {
                if attack_target_menu(session).is_some() {
                    return;
                }
                let decision = expected(session);
                let (slice, _) = try_encoded_v4(session).unwrap();
                assert_eq!(slice.active_action_count, decision.legal_action_count);
                let selected = session
                    .current
                    .as_ref()
                    .unwrap()
                    .candidates
                    .iter()
                    .position(|candidate| match &candidate.semantic {
                        ActionSemanticV1::ChooseAttackerInclusion {
                            attacker, include, ..
                        } => *include == attackers.iter().any(|id| id.0 == attacker.arena_id),
                        ActionSemanticV1::Pass { .. } => true,
                        _ => false,
                    })
                    .expect("a pass or attacker inclusion");
                session
                    .step(decision.episode_id, decision.step, selected as u32)
                    .unwrap();
            }
            panic!("the session never reached the attack-target prompt");
        }

        type V3Rows = (
            FlatActionDecisionSliceV3,
            Vec<FlatActionCoreV1>,
            Vec<FlatActionRefV2>,
            Vec<FlatActionObjectV2>,
        );

        fn v3_slice(
            session: &FastActorSessionV1,
        ) -> Result<V3Rows, FlatActionDecisionSliceErrorV1> {
            let mut actions = vec![FlatActionCoreV1::default(); 16];
            let mut refs = vec![FlatActionRefV2::default(); 64];
            let mut objects = vec![FlatActionObjectV2::default(); 64];
            let slice = session.encode_current_flat_action_slice_v3(
                expected(session),
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut actions,
                    refs: &mut refs,
                    objects: &mut objects,
                },
            )?;
            actions.truncate(slice.active_action_count as usize);
            refs.truncate(slice.active_ref_count as usize);
            objects.truncate(usize::from(slice.active_object_count));
            Ok((slice, actions, refs, objects))
        }

        /// Checks every row of the attack-target menu and returns the index
        /// of the candidate naming `target`.
        fn assert_attack_target_rows(
            session: &FastActorSessionV1,
            actor: PlayerId,
            attacker: ObjectId,
            walker: ObjectId,
            target: Target,
        ) -> (FlatActionDecisionSliceV3, u32) {
            let current = session.current.as_ref().unwrap();
            assert_eq!(current.actor, actor);
            let targets: Vec<_> = current
                .candidates
                .iter()
                .map(|candidate| match &candidate.policy_action {
                    PolicyActionV5::Surface(SurfaceAction::Action(Action::ChooseAttackTarget(
                        target,
                    ))) => *target,
                    other => panic!("non attack-target candidate {other:?}"),
                })
                .collect();
            assert_eq!(
                targets,
                [Target::Player(actor.opponent()), Target::Object(walker)]
            );
            let (slice, actions, refs, objects) = v3_slice(session).unwrap();
            let (v4, v4_objects) = try_encoded_v4(session).unwrap();
            assert_eq!(slice.active_action_count, 2);
            assert_eq!(v4.active_action_count, 2);
            assert_eq!(v4.active_ref_count, slice.active_ref_count);
            assert_eq!(v4_objects, objects);
            for (index, action) in actions.iter().enumerate() {
                assert_eq!(action.kind, FlatActionKindV1::ChooseTarget);
                assert_eq!(action.remaining, 1);
                let own = &refs[action.ref_start as usize
                    ..action.ref_start as usize + usize::from(action.ref_len)];
                assert_eq!(own[0].role, FlatActionRefRoleV1::Attacker);
                assert_eq!(
                    objects[usize::from(own[0].object_index)].controller_relative,
                    0
                );
                match targets[index] {
                    Target::Player(_) => {
                        assert_eq!((action.target_kind, action.target_player), (1, 2));
                        assert_eq!(own.len(), 1);
                    }
                    Target::Object(_) => {
                        assert_eq!((action.target_kind, action.target_player), (2, 0));
                        assert_eq!(own.len(), 2);
                        assert_eq!(own[1].role, FlatActionRefRoleV1::TargetObject);
                        let row = objects[usize::from(own[1].object_index)];
                        assert_eq!(row.controller_relative, 1);
                        assert_eq!(row.zone, flat_zone_v1(Zone::Battlefield));
                    }
                    Target::StackItem(_) => panic!("a stack item is never an attack target"),
                }
            }
            assert!(current.candidates.iter().all(|candidate| matches!(
                &candidate.semantic,
                ActionSemanticV1::ChooseAttackTarget { attacker: reference, .. }
                    if reference.arena_id == attacker.0
            )));
            let index = targets.iter().position(|&t| t == target).unwrap();
            (slice, index as u32)
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_combat_damage_ranges_tensorize_and_bind_each_half_for_both_seats() {
            use crate::state::Step;

            for actor in [PlayerId::P0, PlayerId::P1] {
                let mut state = ready_state_for(actor);
                state.step = Step::DeclareBlockers;
                crate::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
                let source = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
                let blockers = [
                    put(
                        &mut state,
                        actor.opponent(),
                        "Myr Enforcer",
                        Zone::Battlefield,
                    ),
                    put(
                        &mut state,
                        actor.opponent(),
                        "Myr Enforcer",
                        Zone::Battlefield,
                    ),
                ];
                let combat = &mut state.engine.combat;
                combat.attackers_declared = true;
                combat.blockers_declared = true;
                combat.attackers.push(source);
                combat.blocked_by.push((source, blockers.to_vec()));
                for _ in 0..2 {
                    assert!(matches!(
                        crate::engine::advance_until_decision(&mut state),
                        Decision::CastSpellOrPass { .. }
                    ));
                    crate::engine::step(&mut state, Action::Pass).unwrap();
                }
                assert!(matches!(
                    crate::engine::advance_until_decision(&mut state),
                    Decision::ChooseCombatDamageRange {
                        minimum: 0,
                        maximum: 4,
                        split_at: 2,
                        recipient: Target::Object(blocker),
                        ..
                    } if blocker == blockers[0]
                ));
                let frozen = FastActorSessionV1::from_v3_fixture_state(state.clone());
                assert!(matches!(
                    v3_slice(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                ));
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                ));

                for (index, upper_half) in [false, true].into_iter().enumerate() {
                    let mut cube = FastActorSessionV1::from_cube_v1_fixture_state(state.clone());
                    let (slice, actions, _, _) = v3_slice(&cube).unwrap();
                    assert_eq!(actions.len(), 2);
                    for (row, flags) in actions.iter().zip([0, FLAT_ACTION_FLAG_VALUE_V1]) {
                        assert_eq!(row.kind, FlatActionKindV1::ChooseEffectBoolean);
                        assert_eq!((row.minimum, row.maximum, row.number), (0, 4, 2));
                        assert_eq!((row.target_kind, row.ref_len, row.flags), (2, 2, flags));
                    }
                    let tensors = v7_tensors(&cube).unwrap();
                    assert_eq!(tensors.action_ref_action_indices, [0, 0, 1, 1]);
                    assert_ne!(
                        tensors.action_features[..195],
                        tensors.action_features[195..]
                    );
                    assert!(matches!(
                        v7_tensors_edited(&cube, |actions| actions[0].number = 4),
                        Err(crate::native_flat_tensorizer_v2::NativeFlatTensorErrorV2::InvalidActionRange)
                    ));
                    let mut wrong = cube.current.clone().unwrap();
                    wrong.candidates.swap(0, 1);
                    assert_eq!(
                        flat_validate_origin_decision_for_contract_v1(&cube, &wrong),
                        Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
                    );
                    cube.consume_current_flat_action_slice_v3(slice.binding, index as u32)
                        .unwrap();
                    let narrowed = cube.current.as_ref().unwrap();
                    let expected_range = if upper_half { (3, 4) } else { (0, 2) };
                    assert!(matches!(
                        narrowed.origin_decision,
                        PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                            Decision::ChooseCombatDamageRange { minimum, maximum, .. },
                        )) if (minimum, maximum) == expected_range
                    ));
                }
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_attack_target_rows_encode_and_apply_through_binding_for_both_seats() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let (state, attackers, walker) = attack_target_state(actor);
                let mut cube = FastActorSessionV1::from_cube_v1_fixture_state(state);
                drive_to_attack_target(&mut cube, attackers);
                let first = attack_target_menu(&cube).unwrap();
                assert!(attackers.contains(&first));
                let second = *attackers.iter().find(|&&id| id != first).unwrap();

                // The first attacker attacks Jace through its bound row.
                let (first_slice, walker_index) =
                    assert_attack_target_rows(&cube, actor, first, walker, Target::Object(walker));
                assert_full_v4_scoring(&cube);
                let tensors = v7_tensors(&cube).unwrap();
                assert_eq!(tensors.action_ref_action_indices, [0, 1, 1]);
                let attacker_token =
                    i64::from(flat_card_token_v2(cube.state.objects.get(first).card_def));
                let walker_token =
                    i64::from(flat_card_token_v2(cube.state.objects.get(walker).card_def));
                assert_eq!(
                    tensors.action_ref_card_ids,
                    [attacker_token, attacker_token, walker_token]
                );
                for (row, role) in tensors.action_ref_features.chunks_exact(25).zip([3, 3, 5]) {
                    assert_eq!(row[..10].iter().position(|&value| value == 1.0), Some(role));
                }
                for edit in [
                    (|row: &mut FlatScorerActionCoreV2| row.remaining = 2)
                        as fn(&mut FlatScorerActionCoreV2),
                    |row| row.target_player = 1,
                ] {
                    assert!(matches!(
                        v7_tensors_edited(&cube, |actions| edit(&mut actions[0])),
                        Err(crate::native_flat_tensorizer_v2::NativeFlatTensorErrorV2::InvalidActionRange)
                    ));
                }
                cube.consume_current_flat_action_slice_v3(first_slice.binding, walker_index)
                    .unwrap();

                // The second prompt has the same menu shape; the first
                // binding is stale there and changes nothing.
                assert_eq!(attack_target_menu(&cube), Some(second));
                let before = cube.game_state().clone();
                let stale = cube
                    .consume_current_flat_action_slice_v3(first_slice.binding, walker_index)
                    .unwrap_err();
                assert_eq!(stale.code, RlSessionErrorCode::StaleEnvironmentBinding);
                assert_eq!(cube.game_state(), &before);
                let (second_slice, player_index) = assert_attack_target_rows(
                    &cube,
                    actor,
                    second,
                    walker,
                    Target::Player(actor.opponent()),
                );
                let mut tampered = second_slice.binding;
                tampered.0.candidate_order_commitment[0] ^= 1;
                assert_eq!(
                    cube.consume_current_flat_action_slice_v3(tampered, player_index)
                        .unwrap_err()
                        .code,
                    RlSessionErrorCode::StaleEnvironmentBinding
                );
                assert_eq!(cube.game_state(), &before);

                // The second attacker attacks the player. Combat then runs
                // with the recorded targets: the first 4/4 Myr Enforcer
                // kills the three-loyalty Jace and only the second damages
                // the player (both on the player would cost 8).
                let defender = actor.opponent();
                let life = cube.game_state().players[defender.index()].life;
                cube.consume_current_flat_action_slice_v3(second_slice.binding, player_index)
                    .unwrap();
                assert_eq!(attack_target_menu(&cube), None);
                for _ in 0..64 {
                    if cube.game_state().objects.get(walker).zone != Zone::Battlefield {
                        break;
                    }
                    let decision = expected(&cube);
                    let (slice, _) = try_encoded_v4(&cube).unwrap();
                    assert_eq!(slice.active_action_count, decision.legal_action_count);
                    let selected = cube
                        .current
                        .as_ref()
                        .unwrap()
                        .candidates
                        .iter()
                        .position(|candidate| match &candidate.semantic {
                            ActionSemanticV1::ChooseBlockerInclusion { include, .. } => !include,
                            ActionSemanticV1::Pass { .. } => true,
                            _ => false,
                        })
                        .expect("a pass or blocker exclusion");
                    cube.step(decision.episode_id, decision.step, selected as u32)
                        .unwrap();
                }
                let state = cube.game_state();
                assert_eq!(state.objects.get(walker).zone, Zone::Graveyard);
                assert_eq!(state.players[defender.index()].life, life - 4);
                for attacker in attackers {
                    assert_eq!(state.objects.get(attacker).zone, Zone::Battlefield);
                }
            }
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_attack_target_refuses_wrong_targets_and_frozen_paths_still_refuse() {
            for actor in [PlayerId::P0, PlayerId::P1] {
                let (state, attackers, walker) = attack_target_state(actor);
                let mut cube = FastActorSessionV1::from_cube_v1_fixture_state(state);
                drive_to_attack_target(&mut cube, attackers);
                let attacker = attack_target_menu(&cube).unwrap();
                let current = cube.current.as_ref().unwrap().clone();
                let walker_index = current
                    .candidates
                    .iter()
                    .position(|candidate| {
                        matches!(
                            &candidate.semantic,
                            ActionSemanticV1::ChooseAttackTarget {
                                target: TargetRefV1::Object { object },
                                ..
                            } if object.arena_id == walker.0
                        )
                    })
                    .unwrap();

                // A semantic row naming Jace whose executable action attacks
                // the player is refused by the pair and the origin checks.
                let mut wrong_action = current.clone();
                wrong_action.candidates[walker_index].policy_action =
                    PolicyActionV5::Surface(SurfaceAction::Action(Action::ChooseAttackTarget(
                        Target::Player(actor.opponent()),
                    )));
                assert_eq!(
                    flat_validate_semantic_policy_pair_for_contract_v1(
                        &cube,
                        &wrong_action.candidates[walker_index]
                    ),
                    Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
                );
                assert_eq!(
                    flat_validate_origin_decision_for_contract_v1(&cube, &wrong_action),
                    Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
                );
                let mut corrupted = cube.clone();
                corrupted.current = Some(wrong_action);
                assert!(try_encoded_v4(&corrupted).is_err());
                assert!(v3_slice(&corrupted).is_err());

                // A consistent row for an object that is not a legal attack
                // target (the attacker itself) is refused by the origin.
                let mut illegal = current.clone();
                let own = Target::Object(attacker);
                let reference = match &illegal.candidates[walker_index].semantic {
                    ActionSemanticV1::ChooseAttackTarget { attacker, .. } => attacker.clone(),
                    _ => unreachable!(),
                };
                illegal.candidates[walker_index].policy_action =
                    PolicyActionV5::Surface(SurfaceAction::Action(Action::ChooseAttackTarget(own)));
                if let ActionSemanticV1::ChooseAttackTarget { target, .. } =
                    &mut illegal.candidates[walker_index].semantic
                {
                    *target = TargetRefV1::Object { object: reference };
                }
                assert_eq!(
                    flat_validate_semantic_policy_pair_for_contract_v1(
                        &cube,
                        &illegal.candidates[walker_index]
                    ),
                    Ok(())
                );
                assert_eq!(
                    flat_validate_origin_decision_for_contract_v1(&cube, &illegal),
                    Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
                );
                // An extra or missing row is refused as well.
                let mut missing = current.clone();
                missing.candidates.truncate(1);
                assert_eq!(
                    flat_validate_origin_decision_for_contract_v1(&cube, &missing),
                    Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
                );

                // The frozen helpers keep their exact refusal for the real
                // candidates, and the frozen V3 mode refuses the same state.
                assert_eq!(
                    flat_validate_origin_decision_v1(&current, cube.game_state()),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                );
                for candidate in &current.candidates {
                    assert_eq!(
                        flat_validate_semantic_policy_pair_v1(candidate),
                        Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                    );
                    assert_eq!(
                        flat_action_core_and_refs_v1(
                            &candidate.semantic,
                            actor.into(),
                            0,
                            |_, _, _, _| Ok(())
                        ),
                        Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                    );
                }
                let frozen = FastActorSessionV1::from_v3_fixture_state(cube.game_state().clone());
                assert_eq!(attack_target_menu(&frozen), Some(attacker));
                assert!(matches!(
                    try_encoded_v4(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                ));
                assert!(matches!(
                    v3_slice(&frozen),
                    Err(FlatActionDecisionSliceErrorV1::UnsupportedActionSemantic)
                ));
            }
        }

        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        fn removed_card_state(name: &str, zone: Zone) -> GameState {
            let mut state = ready_state_for(PlayerId::P0);
            state.active_player = PlayerId::P0;
            state.priority_player = PlayerId::P0;
            put(&mut state, PlayerId::P0, name, zone);
            state
        }

        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        fn assert_removed_family_refuses_like_v3(family: &str, state: GameState) {
            let cube = FastActorSessionV1::from_cube_v1_fixture_state(state.clone());
            let frozen = FastActorSessionV1::from_v3_fixture_state(state);
            match (cube.current_response(), frozen.current_response()) {
                (
                    FastActorResponseV1::Terminal(cube_terminal),
                    FastActorResponseV1::Terminal(frozen_terminal),
                ) => assert_eq!(
                    cube_terminal.terminal_reason, frozen_terminal.terminal_reason,
                    "{family}: terminal refusal differs from frozen V3"
                ),
                (
                    FastActorResponseV1::Decision(cube_decision),
                    FastActorResponseV1::Decision(frozen_decision),
                ) => {
                    let cube_encoding = try_encoded_v4(&cube);
                    let frozen_encoding = try_encoded_v4(&frozen);
                    assert_eq!(
                        cube_encoding, frozen_encoding,
                        "{family}: action encoding differs from frozen V3"
                    );
                    let cube_observation = cube.flat_policy_observation_v4(cube_decision);
                    let frozen_observation = frozen.flat_policy_observation_v4(frozen_decision);
                    assert_eq!(
                        cube_observation, frozen_observation,
                        "{family}: observation differs from frozen V3"
                    );
                    assert!(
                        cube_encoding.is_err() || cube_observation.is_err(),
                        "{family}: CubeV1 unexpectedly accepted the removed family"
                    );
                }
                (cube_response, frozen_response) => panic!(
                    "{family}: refusal kind differs: Cube={cube_response:?}, V3={frozen_response:?}"
                ),
            }
        }

        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        #[test]
        fn cube_removed_successor_families_refuse_exactly_like_frozen_v3() {
            type RemovedCard = (&'static str, Zone, fn(&GameState) -> bool);
            let cards: [RemovedCard; 6] = [
                (
                    "Fishing Pole",
                    Zone::Battlefield,
                    crate::fishing_pole_v39::lifecycle::requires_successor,
                ),
                (
                    "Heraldic Banner",
                    Zone::Hand,
                    crate::heraldic_banner_v1::requires_successor,
                ),
                (
                    "Krenko, Mob Boss",
                    Zone::Battlefield,
                    crate::krenko_v1::requires_successor,
                ),
                (
                    "Zul Ashur, Lich Lord",
                    Zone::Battlefield,
                    crate::zul_ashur_v1::requires_successor,
                ),
                (
                    "Arahbo, the First Fang",
                    Zone::Battlefield,
                    crate::arahbo_v1::requires_successor,
                ),
                (
                    "Garruk's Uprising",
                    Zone::Battlefield,
                    crate::garruks_uprising_v1::requires_successor,
                ),
            ];
            for (family, zone, requires_successor) in cards {
                let state = removed_card_state(family, zone);
                assert!(requires_successor(&state), "{family}: fixture is inactive");
                assert_removed_family_refuses_like_v3(family, state);
            }

            let mut inspiration = removed_card_state("Inspiration from Beyond", Zone::Hand);
            let inspiration_source = inspiration.players[0].hand[0];
            inspiration.players[0].mana_pool[crate::mana::ManaColor::C.pool_index()] = 2;
            inspiration.players[0].mana_pool[crate::mana::ManaColor::U.pool_index()] = 1;
            crate::engine::issue_and_step_for_test(
                &mut inspiration,
                crate::engine::Action::CastSpell(inspiration_source),
            )
            .unwrap();
            assert!(crate::inspiration_observation_v1::requires_successor(
                &inspiration
            ));
            assert_removed_family_refuses_like_v3("Inspiration from Beyond", inspiration);

            let mut banishing = removed_card_state("Banishing Light", Zone::Hand);
            let source = banishing.players[0].hand[0];
            propose_and_commit(
                &mut banishing,
                ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            assert!(crate::banishing_light_v1::requires_successor(&banishing));
            assert_removed_family_refuses_like_v3("Banishing Light", banishing);

            let mut fiery = removed_card_state("Fiery Annihilation", Zone::Hand);
            let fiery_source = fiery.players[0].hand[0];
            let fiery_target = put(
                &mut fiery,
                PlayerId::P0,
                "Llanowar Elves",
                Zone::Battlefield,
            );
            let fiery_source_contract =
                crate::state::AbilitySourceContractV4::capture(&fiery, fiery_source);
            let fiery_target_contract = crate::state::StackTargetContractV4::capture(
                &fiery,
                crate::state::Target::Object(fiery_target),
            );
            crate::event::install_exile_if_dies(
                &mut fiery,
                fiery_source_contract,
                fiery_target_contract,
            );
            assert!(crate::fiery_annihilation_v1::requires_successor(&fiery));
            assert_removed_family_refuses_like_v3("Fiery Annihilation / ExileIfDies", fiery);

            let mut outcome = removed_card_state("Herald of Eternal Dawn", Zone::Hand);
            let herald = outcome.players[0].hand[0];
            propose_and_commit(
                &mut outcome,
                ProposedEvent::zone_change(herald, Zone::Battlefield),
            );
            assert!(crate::game_outcome_protection_v1::requires_successor(
                &outcome,
                Some(PlayerId::P0)
            ));
            assert!(crate::game_outcome_protection_v1::active(&outcome, herald));
            assert_removed_family_refuses_like_v3("Herald of Eternal Dawn", outcome);

            let grants = removed_card_state("Akroma's Memorial", Zone::Battlefield);
            assert!(
                crate::controlled_creature_grants_v1::require_legacy_consumer_supported(&grants)
                    .is_err()
            );
            assert_removed_family_refuses_like_v3("Akroma's Memorial", grants);

            let mut prevention = removed_card_state("Fleeting Flight", Zone::Hand);
            let prevention_source = prevention.players[0].hand[0];
            let prevention_target = put(
                &mut prevention,
                PlayerId::P0,
                "Llanowar Elves",
                Zone::Battlefield,
            );
            crate::event::install_combat_damage_prevention(
                &mut prevention,
                prevention_source,
                prevention_target,
            );
            assert!(prevention.engine.active_replacements.iter().any(|row| matches!(
                row.kind,
                crate::event::ReplacementEffectKind::PreventCombatDamageToObjectUntilEndOfTurn { .. }
            )));
            assert_removed_family_refuses_like_v3("Fleeting Flight", prevention);

            let mut control = removed_card_state("Involuntary Employment", Zone::Hand);
            let control_source = control.players[0].hand[0];
            put(
                &mut control,
                PlayerId::P1,
                "Llanowar Elves",
                Zone::Battlefield,
            );
            control.players[0].mana_pool[crate::mana::ManaColor::C.pool_index()] = 3;
            control.players[0].mana_pool[crate::mana::ManaColor::R.pool_index()] = 2;
            crate::engine::issue_and_step_for_test(
                &mut control,
                crate::engine::Action::CastSpell(control_source),
            )
            .unwrap();
            assert!(
                crate::effect::temporary_control_v1::refuse_legacy_observation(&control).is_err()
            );
            assert_removed_family_refuses_like_v3("Involuntary Employment", control);
        }

        fn time_walk_rank(action: &ActionSemanticV1) -> u8 {
            match action {
                ActionSemanticV1::ChooseLondonMulligan {
                    mulligan: false, ..
                }
                | ActionSemanticV1::PlayLand { .. } => 0,
                ActionSemanticV1::CastSpell { .. } => 1,
                ActionSemanticV1::Pass { .. } => 10,
                ActionSemanticV1::ActivateManaAbility { .. }
                | ActionSemanticV1::ActivateAbility { .. } => 11,
                _ => 5,
            }
        }

        fn time_walk_action(session: &FastActorSessionV1) -> u32 {
            session
                .current
                .as_ref()
                .unwrap()
                .candidates
                .iter()
                .enumerate()
                .min_by_key(|(index, candidate)| (time_walk_rank(&candidate.semantic), *index))
                .map(|(index, _)| index as u32)
                .unwrap()
        }

        #[cfg(feature = "eternal-fixtures")]
        #[test]
        fn cube_time_walk_reaches_natural_end_and_frozen_v3_refuses_the_same_state() {
            let island = crate::card_def::card_id_by_name("Island").unwrap();
            let walk = crate::card_def::card_id_by_name("Time Walk").unwrap();
            let walker_deck = [vec![island; 17], vec![walk; 23]].concat();
            let mut session = FastActorSessionV1::reset_cube_pauper_london_windows_deck_format_v1(
                11,
                0x5449_4d45,
                65_536,
                32_768,
                ["walk".into(), "islands".into()],
                [walker_deck, vec![island; 40]],
                PlayerId::P0,
                [PauperMulliganModeV1::Learned; 2],
                [crate::priority_action_windows_v1::SeatPriorityWindowsV1::HarnessV2; 2],
                Some(crate::sideboard::DeckFormatV1::Limited40V1),
                false,
            )
            .unwrap();

            let mut first_extra = None;
            let mut took_extra = false;
            let mut steps = 0;
            let terminal = loop {
                assert!(steps < 32_768, "Time Walk game did not end");
                match session.current_response() {
                    FastActorResponseV1::Terminal(terminal) => break terminal,
                    FastActorResponseV1::Decision(decision) => {
                        if session.game_state().extra_turn_v1.is_some() {
                            first_extra.get_or_insert_with(|| session.game_state().clone());
                            took_extra |= session
                                .game_state()
                                .extra_turn_v1
                                .as_ref()
                                .is_some_and(|turn| turn.current_extra.is_some());
                            // Cube retains flat text during extra turns; the
                            // public turn schedule still belongs to FlatV9 (T6).
                            session.flat_policy_observation_v4(decision).unwrap();
                        }
                        let (slice, _) = try_encoded_v4(&session).unwrap();
                        assert_eq!(slice.active_action_count, decision.legal_action_count);
                        let selected = time_walk_action(&session);
                        session
                            .step(decision.episode_id, decision.step, selected)
                            .unwrap();
                        steps += 1;
                    }
                }
            };
            assert_eq!(
                terminal.terminal_classification,
                TerminalClassificationV1::Natural
            );
            assert!(took_extra, "the scheduled extra turn was taken");
            let extra = first_extra.expect("a Time Walk resolved");

            let raw_error = crate::rl::observe_policy_v6_unhashed_for_flat_policy(
                &extra,
                &PolicySurfaceV5::new_for_session(),
                extra.priority_player,
                0,
                0,
                0,
                1,
            )
            .unwrap_err();
            assert_eq!(
                raw_error.0,
                "extra turns require their selected public/Human successor"
            );
            let frozen = FastActorSessionV1::from_v3_fixture_state(extra.clone());
            match frozen.current_response() {
                FastActorResponseV1::Terminal(terminal) => assert_eq!(
                    terminal.terminal_reason,
                    "fail_closed:extra turns require V23 owning transport"
                ),
                FastActorResponseV1::Decision(decision) => assert!(matches!(
                    frozen.flat_policy_observation_v4(decision),
                    Err(FlatActionDecisionSliceErrorV1::CorruptCurrentBinding)
                )),
            }

            let cube = FastActorSessionV1::from_cube_v1_fixture_state(extra);
            let (slice, _) = try_encoded_v4(&cube).unwrap();
            assert_eq!(
                slice.active_action_count,
                expected(&cube).legal_action_count
            );
            // Builds without refusal; schedule visibility is FlatV9's (T6).
            cube.flat_policy_observation_v4(expected(&cube)).unwrap();
            assert_full_v4_scoring(&cube);
        }
    }

    fn pending_source_ordinals(objects: &[FlatActionObjectV2]) -> Vec<u16> {
        let mut ordinals: Vec<u16> = objects
            .iter()
            .filter(|row| row.group == FlatActionObjectGroupV1::HistoricalPublicSource)
            .map(|row| row.actor_visible_ordinal)
            .collect();
        ordinals.sort_unstable();
        ordinals
    }

    /// V4 sibling of
    /// `flat_action_v3::tests::v3_active_goad_is_include_only_at_every_prefix_and_v2_pair_is_unchanged`:
    /// an always-run, outcome-asserting proof that
    /// `validate_origin_decision_against_reordered_candidates_v4` actually
    /// handles the goaded-attacker `AttackerInclusion` shrink (a fixed
    /// `[exclude, include]` pair reduced by `normalize_candidates`'s
    /// retain-filter to a single forced `include` candidate when the
    /// attacker is goaded), not merely "does not error" -- the only prior
    /// coverage was the `#[ignore]`d 20-game soak
    /// (`expanded_deck_training_v1.rs`'s
    /// `v4_gameplay_soak_over_standard_decks_completes_every_seed`), which
    /// asserts nothing about this specific decision. Reuses the same
    /// `goaded_attacker_fixture_state_v3` fixture the V3 test does (a real
    /// Arena-room goad, staged with an ordinary creature on either side of
    /// the goaded one), encodes every `AttackerInclusion` prefix through
    /// `encode_current_flat_action_slice_v4`, and drives the selected index
    /// through the same `session.step` real V4 gameplay uses (there is no
    /// V4-specific consume wrapper: `encode_current_flat_action_slice_v4` is
    /// cache-free, so nothing needs re-validating against a cached V4
    /// binding before stepping).
    #[test]
    fn v4_active_goad_is_include_only_at_every_prefix_and_apply_updates_declared_attackers() {
        for goad_first in [true, false] {
            let (state, goaded, ordinary) = goaded_attacker_fixture_state_v3(goad_first);
            let mut session = FastActorSessionV1::from_v3_fixture_state(state);
            for _ in 0..2 {
                let decision = expected(&session);
                assert_eq!(
                    decision.decision_kind,
                    FastActorDecisionKindV1::AttackerInclusion
                );
                let current = session.current.as_ref().unwrap();
                let ActionSemanticV1::ChooseAttackerInclusion { attacker, .. } =
                    &current.candidates[0].semantic
                else {
                    unreachable!()
                };
                let is_goaded = attacker.arena_id == goaded.0;
                assert_eq!(current.candidates.len(), if is_goaded { 1 } else { 2 });
                if is_goaded {
                    assert!(matches!(
                        current.candidates[0].semantic,
                        ActionSemanticV1::ChooseAttackerInclusion { include: true, .. }
                    ));
                }
                let (slice, _) = encoded_v4(&session);
                assert_eq!(
                    slice.active_action_count,
                    if is_goaded { 1 } else { 2 },
                    "the V4 action slice must encode the single forced include candidate for \
                     the goaded attacker, and the ordinary optional pair otherwise"
                );
                // Index zero means forced include for the goaded creature,
                // and voluntary exclude for the ordinary creature (same
                // convention the V3 test uses).
                session.step(decision.episode_id, decision.step, 0).unwrap();
            }
            assert!(session.state.engine.combat.attackers.contains(&goaded));
            assert!(!session.state.engine.combat.attackers.contains(&ordinary));
        }
    }

    #[test]
    fn raw_origin_view_matches_clone_and_clear_for_filtered_and_hidden_menus() {
        for state in [
            goaded_attacker_fixture_state_v3(true).0,
            hidden_order_triggers_state_v1(2).0,
        ] {
            let session = FastActorSessionV1::from_v3_fixture_state(state);
            let current = session.current.as_ref().unwrap();
            let raw = crate::rl::core_policy_action_candidates_v5(
                &current.origin_decision,
                &session.state,
            )
            .unwrap();
            assert_eq!(raw.len(), 2);
            if current.flat_action_cache_v2.is_some() {
                assert_eq!(current.candidates.len(), 1);
            } else {
                assert_eq!(
                    current.flat_action_cache_error_v2,
                    Some(FlatActionDecisionSliceErrorV1::HiddenActionReference)
                );
            }

            let mut reference = current.clone();
            reference.flat_action_cache = None;
            reference.flat_action_cache_error = None;
            reference.flat_action_cache_v2 = None;
            reference.flat_action_cache_error_v2 = None;
            reference.candidates = raw.clone();
            let rows = raw.as_ptr();
            let view = raw_origin_view_v4(current, raw);
            assert_eq!(view.candidates.as_ptr(), rows);
            assert_eq!(view, reference);

            let extension = observation_extensions_v4(&session, current.actor).unwrap();
            let normalized = super::super::flat_action_v3::normalize_owned_candidates(
                view.candidates,
                &extension,
                &session,
                &view.origin_decision,
            )
            .unwrap();
            assert_eq!(normalized.as_ptr(), rows);
            assert_eq!(normalized, current.candidates);
        }
    }

    #[test]
    fn v4_rebuilt_library_menus_match_the_canonical_live_order() {
        use crate::policy_observation_v6::tests::forest_search_state;

        let mut reordered = false;
        for reverse in [false, true] {
            let session = FastActorSessionV1::from_v3_fixture_state(forest_search_state(
                reverse,
                "Lightning Bolt",
            ));
            let current = session.current.as_ref().unwrap();
            let extension = observation_extensions_v4(&session, current.actor).unwrap();
            assert!(extension.decision_local_library.is_some());
            let raw = crate::rl::core_policy_action_candidates_v5(
                &current.origin_decision,
                &session.state,
            )
            .unwrap();
            assert_eq!(raw.len(), current.candidates.len());
            // A frozen source can change the semantic alone. Require a real
            // change in the order of the executable targets.
            reordered |= raw
                .iter()
                .zip(&current.candidates)
                .any(|(a, b)| a.policy_action != b.policy_action);
            validate_origin_decision_against_reordered_candidates_v4(&session, current, &extension)
                .unwrap();
        }
        assert!(reordered);
    }

    #[test]
    fn v4_rechecks_live_order_and_binding_after_success() {
        use super::super::flat_action_v3::CLONED_NORMALIZATION_ROWS;

        let initial = CLONED_NORMALIZATION_ROWS.get();
        let (state, _, _) = goaded_attacker_fixture_state_v3(false);
        let mut session = FastActorSessionV1::from_v3_fixture_state(state);
        let prepared = CLONED_NORMALIZATION_ROWS.get();
        assert!(
            prepared > initial,
            "V3 preparation exercises the defensive copy"
        );
        let decision = expected(&session);
        assert_eq!(decision.legal_action_count, 2);
        let before = session.current.clone();
        let encoded = encoded_v4(&session);

        // Both actions still have valid semantics. Only their order changed.
        session.current.as_mut().unwrap().candidates.swap(0, 1);
        assert_eq!(
            try_encoded_v4(&session).unwrap_err(),
            FlatActionDecisionSliceErrorV1::InvalidDecisionRelation
        );
        assert_eq!(
            session
                .diagnostic_current_decision_input_v4(decision)
                .unwrap_err(),
            FlatActionDecisionSliceErrorV1::InvalidDecisionRelation
        );
        assert!(session
            .diagnose_current_decision_input_v4(decision)
            .starts_with("normalized_differs fresh=2 live=2 at 0:"));
        session.current.as_mut().unwrap().candidates.swap(0, 1);

        session.current.as_mut().unwrap().bound_policy_step_count ^= 1;
        assert_eq!(
            try_encoded_v4(&session).unwrap_err(),
            FlatActionDecisionSliceErrorV1::CorruptCurrentBinding
        );
        assert_eq!(
            session.diagnose_current_decision_input_v4(decision),
            "binding_header CorruptCurrentBinding"
        );
        session.current.as_mut().unwrap().bound_policy_step_count ^= 1;
        assert_eq!(encoded_v4(&session), encoded);
        assert_eq!(session.current, before);
        assert_eq!(CLONED_NORMALIZATION_ROWS.get(), prepared);
    }

    #[test]
    fn v4_single_hidden_choose_targets_resolves_by_frozen_contract_same_as_v3() {
        // The V4 action-slice resolver must keep agreeing with V3 on the
        // single-position ChooseTargets case it already handles: this is
        // the "prove V3 bit-identity" fixture from item 14, encoded through
        // both paths, asserting they agree.
        let (mut state, hunter, _goaded, _ordinary) =
            avenging_hunter_undercity_arena_choose_targets_state_v1(false);
        shuffle_trigger_source_into_library_v1(&mut state, hunter, PlayerId::P0);
        let session = FastActorSessionV1::from_v3_fixture_state(state);

        let mut v3_actions = vec![FlatActionCoreV1::default(); 128];
        let mut v3_refs = vec![FlatActionRefV2::default(); 256];
        let mut v3_objects = vec![FlatActionObjectV2::default(); 128];
        let v3_result = session
            .encode_current_flat_action_slice_v3(
                expected(&session),
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut v3_actions,
                    refs: &mut v3_refs,
                    objects: &mut v3_objects,
                },
            )
            .unwrap();
        v3_objects.truncate(usize::from(v3_result.active_object_count));

        let (_v4_result, v4_objects) = encoded_v4(&session);

        assert_eq!(
            pending_source_ordinals(&v3_objects),
            pending_source_ordinals(&v4_objects)
        );
        assert_eq!(
            v3_objects, v4_objects,
            "V4 must reproduce the exact V3 row set for this decision"
        );
    }

    #[test]
    fn v4_single_hidden_order_triggers_succeeds_where_v3_still_errors() {
        let (mut state, sources) = hidden_order_triggers_state_v1(2);
        // Only position 0 is hidden; move position 1 back to the battlefield
        // (ordinary, resolvable) so this fixture exercises exactly one
        // hidden position inside a real `Decision::OrderTriggers`.
        let visible = sources[1];
        state.players[PlayerId::P0.index()]
            .library
            .retain(|&id| id != visible);
        {
            let live = state.objects.get_mut(visible);
            assert_eq!(live.zone, Zone::Library);
            live.zone = Zone::Battlefield;
            live.zone_change_count += 1;
        }
        state.players[PlayerId::P0.index()]
            .battlefield
            .push(visible);

        let session = FastActorSessionV1::from_v3_fixture_state(state);
        assert!(matches!(
            session.current.as_ref().unwrap().origin_decision,
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(Decision::OrderTriggers { .. }))
        ));

        // V3's own action-slice encoder must still raise HiddenActionReference:
        // this residual is permanent for the frozen V3 path (never fixed
        // there), so this assertion documents, rather than merely assumes,
        // that this fixture actually reproduces the gap this work closes
        // only for V4.
        let mut v3_actions = vec![FlatActionCoreV1::default(); 128];
        let mut v3_refs = vec![FlatActionRefV2::default(); 256];
        let mut v3_objects = vec![FlatActionObjectV2::default(); 128];
        let v3_error = session
            .encode_current_flat_action_slice_v3(
                expected(&session),
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut v3_actions,
                    refs: &mut v3_refs,
                    objects: &mut v3_objects,
                },
            )
            .unwrap_err();
        assert_eq!(
            v3_error,
            FlatActionDecisionSliceErrorV1::HiddenActionReference
        );

        let (result, objects) = encoded_v4(&session);
        assert!(result.active_action_count > 0);
        let pending_rows: Vec<_> = objects
            .iter()
            .filter(|row| row.group == FlatActionObjectGroupV1::HistoricalPublicSource)
            .collect();
        assert_eq!(pending_rows.len(), 1);
        assert_eq!(pending_rows[0].actor_visible_ordinal, 1);
        assert!(objects
            .iter()
            .any(|row| row.group == FlatActionObjectGroupV1::SelfBattlefield));
    }

    fn multi_hidden_order_triggers_case(count: usize) {
        let (state, _sources) = hidden_order_triggers_state_v1(count);
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        assert!(matches!(
            session.current.as_ref().unwrap().origin_decision,
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(Decision::OrderTriggers { .. }))
        ));

        // V3 remains permanently gapped for every position beyond 0 (and,
        // per the shared gate, gapped for OrderTriggers entirely).
        let mut v3_actions = vec![FlatActionCoreV1::default(); 128];
        let mut v3_refs = vec![FlatActionRefV2::default(); 256];
        let mut v3_objects = vec![FlatActionObjectV2::default(); 128];
        let v3_error = session
            .encode_current_flat_action_slice_v3(
                expected(&session),
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut v3_actions,
                    refs: &mut v3_refs,
                    objects: &mut v3_objects,
                },
            )
            .unwrap_err();
        assert_eq!(
            v3_error,
            FlatActionDecisionSliceErrorV1::HiddenActionReference
        );

        let (result, objects) = encoded_v4(&session);
        assert!(result.active_action_count > 0);
        let ordinals = pending_source_ordinals(&objects);
        assert_eq!(
            ordinals.len(),
            count,
            "every hidden position must gain exactly one row"
        );
        let mut expected_ordinals: Vec<u16> = (1..=count as u16).collect();
        expected_ordinals.sort_unstable();
        assert_eq!(
            ordinals, expected_ordinals,
            "ordinals must be collision-free and match the ceiling(=1, empty stack)+position formula"
        );
        let unique: std::collections::BTreeSet<_> = ordinals.iter().copied().collect();
        assert_eq!(
            unique.len(),
            count,
            "no two hidden positions may share an ordinal"
        );
    }

    #[test]
    fn v4_multi_hidden_order_triggers_two_simultaneous() {
        multi_hidden_order_triggers_case(2);
    }

    #[test]
    fn v4_multi_hidden_order_triggers_seven_simultaneous_at_the_flat_action_ceiling() {
        assert_eq!(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1, 7);
        multi_hidden_order_triggers_case(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1);
    }

    /// Adversarial-review MAJOR-finding regression: two simultaneously
    /// hidden pending triggers sharing one physical source object (same
    /// `arena_id`) must each resolve to their OWN distinct ordinal, not
    /// collapse into one via an arena-id scan (which would either silently
    /// alias both positions to the first match, or -- with the old dedup
    /// key -- raise `InvalidActionReference` on the second). Position 0 and
    /// position 1 must both appear, with distinct ordinals, and the two
    /// `FlatActionObjectV2` rows must actually be distinct (`canonical_key`
    /// differs), proving they are two model objects, not one reused twice.
    #[test]
    fn v4_two_hidden_positions_sharing_one_physical_source_resolve_distinctly() {
        let (state, shared_object) = hidden_order_triggers_shared_source_state_v1();
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        assert!(matches!(
            session.current.as_ref().unwrap().origin_decision,
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(Decision::OrderTriggers { .. }))
        ));
        let (result, objects) = encoded_v4(&session);
        assert!(result.active_action_count > 0);
        let pending_rows: Vec<_> = objects
            .iter()
            .filter(|row| row.group == FlatActionObjectGroupV1::HistoricalPublicSource)
            .collect();
        assert_eq!(
            pending_rows.len(),
            2,
            "both positions must gain their own row despite sharing one physical source"
        );
        let mut ordinals: Vec<u16> = pending_rows
            .iter()
            .map(|row| row.actor_visible_ordinal)
            .collect();
        ordinals.sort_unstable();
        assert_eq!(
            ordinals,
            vec![1, 2],
            "ceiling(=1, empty stack) + position 0 and + position 1"
        );
        assert_ne!(
            pending_rows[0].canonical_key(),
            pending_rows[1].canonical_key(),
            "the two positions must be two distinct model objects, not one row reused twice"
        );
        // Both rows still carry the one shared physical card's identity
        // (same card_token/zone/zone_change_count -- only the ordinal
        // differs, which is exactly what disambiguates the two positions).
        assert_eq!(pending_rows[0].card_token, pending_rows[1].card_token);
        assert_eq!(
            pending_rows[0].zone_change_count,
            pending_rows[1].zone_change_count
        );
        let _ = shared_object;
    }

    /// Burst-2 regression: two simultaneous `OrderTriggers` positions (0 and
    /// 1) whose one shared physical source is VISIBLE (still on the
    ///    battlefield, not hidden) must resolve to one shared
    ///    `SelfBattlefield` row, not two, and must never raise
    ///    `DuplicateCanonicalObject`. Before the fix, `position` was
    ///    unconditionally part of the dedup key, so position 1's
    ///    byte-identical resolution was treated as a NEW entry and rejected as
    ///    a canonical-key collision against position 0's already-recorded
    ///    entry. Reproduces the real burst-2 finding (seed
    ///    16977991839826055713, Faeries vs Affinity, step 303, a `Surface`
    ///    decision) mechanically, without depending on that real game or its
    ///    policy weights. V3 is proven unaffected on the identical state: V3's
    ///    action-slice encoder has never had a position-sensitive path at all
    ///    (its own single, always-position-0 hidden fallback aside), so its
    ///    plain arena_id dedup already collapses this case correctly, and did
    ///    before and after this fix.
    #[test]
    fn v4_two_visible_order_triggers_positions_sharing_one_physical_source_share_one_row() {
        let (state, shared_object) = visible_order_triggers_shared_source_state_v1();
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        assert!(matches!(
            session.current.as_ref().unwrap().origin_decision,
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(Decision::OrderTriggers { .. }))
        ));

        // V3 must accept this decision too (same live-source arena_id dedup
        // it has always used), never `DuplicateCanonicalObject` or any
        // other error -- proving V3 is unaffected by this class of defect.
        let mut v3_actions = vec![FlatActionCoreV1::default(); 128];
        let mut v3_refs = vec![FlatActionRefV2::default(); 256];
        let mut v3_objects = vec![FlatActionObjectV2::default(); 128];
        session
            .encode_current_flat_action_slice_v3(
                expected(&session),
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut v3_actions,
                    refs: &mut v3_refs,
                    objects: &mut v3_objects,
                },
            )
            .unwrap();

        let (result, objects) = encoded_v4(&session);
        assert!(result.active_action_count > 0);
        let battlefield_rows: Vec<_> = objects
            .iter()
            .filter(|row| row.group == FlatActionObjectGroupV1::SelfBattlefield)
            .collect();
        assert_eq!(
            battlefield_rows.len(),
            1,
            "both positions share one physical, visible source and must collapse to one row, \
             matching V3's plain arena_id dedup for the same live-source case"
        );
        assert!(objects
            .iter()
            .all(|row| row.group != FlatActionObjectGroupV1::HistoricalPublicSource));
        let _ = shared_object;
    }

    /// fg-b regression (`InvalidActionReference`, V4 self-play, Wildfire vs
    /// Affinity, seed 7167950909562342456, step 219, actor P1, Surface,
    /// `legal_action_count` 2): two `OrderTriggers` positions whose shared
    /// source token has ceased to exist. The live reference names an object
    /// no zone list holds, so the ordinary lookup has no ordinal for it. Each
    /// position must resolve by its frozen public `source_contract`, exactly
    /// as a hidden source does: one `HistoricalPublicSource` row per position.
    #[test]
    fn v4_order_triggers_from_a_ceased_token_resolve_by_frozen_contract() {
        let (state, token) = ceased_token_order_triggers_shared_source_state_v1();
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        assert!(matches!(
            session.current.as_ref().unwrap().origin_decision,
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(Decision::OrderTriggers { .. }))
        ));
        let live = session.state.objects.try_get(token).unwrap();
        assert_eq!(
            flat_visible_action_object_components_v4(
                &session.state,
                PlayerId::P0,
                0,
                &CardStableRefV1 {
                    arena_id: token.0,
                    card_db_id: live.card_def,
                    owner: PlayerSeatV1::P0,
                    controller: PlayerSeatV1::P0,
                    zone: Zone::Graveyard,
                    zone_change_count: live.zone_change_count,
                },
            )
            .unwrap_err(),
            FlatActionDecisionSliceErrorV1::InvalidActionReference,
            "the live (ceased) incarnation itself stays unresolvable"
        );

        let (result, objects) = encoded_v4(&session);
        assert_eq!(result.active_action_count, 2);
        let pending_rows: Vec<_> = objects
            .iter()
            .filter(|row| row.group == FlatActionObjectGroupV1::HistoricalPublicSource)
            .collect();
        assert_eq!(pending_rows.len(), 2, "one row per position");
        assert_eq!(
            pending_source_ordinals(&objects),
            vec![1, 2],
            "ceiling(=1, empty stack) + position 0 and + position 1"
        );
        for row in &pending_rows {
            assert_eq!(row.zone, flat_zone_v1(Zone::Battlefield));
            assert_eq!(row.zone_change_count, 0, "the incarnation that triggered");
        }
        assert_eq!(objects.len(), 2, "no row for the ceased live incarnation");
    }

    /// Campaign-001 block-1 regression, fast self-contained unit fixture
    /// for the mechanism (see `flat_stack_action_object_ordinal_v4`'s doc
    /// comment and `spell_and_own_cast_trigger_shared_source_state_v1`):
    /// an ordinary object reference to a card that is itself a spell on the
    /// stack must resolve to that spell's own stack position, even while a
    /// `home_zone: Zone::Stack` triggered ability it sourced (Writhing
    /// Chrysalis's cast trigger) also sits on the stack claiming the same
    /// `source`. Before this fix, `flat_stack_action_object_ordinal_v1`'s
    /// same-`source` ambiguity guard could not tell the two stack entries
    /// apart and raised `InvalidActionReference` for both V3 and V4 alike
    /// (the real crash: campaign-001 block 1, seed 3157112932801185221,
    /// Terror vs Wildfire, step 155, `V4 actor-visible encoding:
    /// Action(InvalidActionReference)`).
    ///
    /// V3 confirmed unaffected on the identical synthetic state: it never
    /// gained the spell-kind preference, so
    /// `flat_visible_action_object_components_v1` still hits the same
    /// pre-existing ambiguity error it always has, exactly as before this
    /// fix -- this class of state was simply never resolvable through
    /// either generation until now.
    #[test]
    fn v4_spell_resolves_to_its_own_stack_position_despite_its_own_cast_trigger_sharing_source() {
        let (state, object) = spell_and_own_cast_trigger_shared_source_state_v1();
        let card_db_id = crate::card_def::card_id_by_name("Writhing Chrysalis").unwrap();
        let live = state.objects.try_get(object).unwrap();
        assert_eq!(live.zone, Zone::Stack);
        let reference = CardStableRefV1 {
            arena_id: object.0,
            card_db_id,
            owner: PlayerSeatV1::P0,
            controller: PlayerSeatV1::P0,
            zone: Zone::Stack,
            zone_change_count: live.zone_change_count,
        };

        let (object_row, position_sensitive) =
            flat_visible_action_object_v4(&state, PlayerId::P0, 0, &reference)
                .expect("V4 must resolve the spell's own stack position unambiguously");
        assert_eq!(object_row.group, FlatActionObjectGroupV1::Stack);
        assert_eq!(
            object_row.actor_visible_ordinal, 0,
            "the spell was pushed at stack position 0"
        );
        assert!(!position_sensitive);

        assert_eq!(
            flat_visible_action_object_components_v1(&state, PlayerId::P0, &reference).unwrap_err(),
            FlatActionDecisionSliceErrorV1::InvalidActionReference,
            "V3 must stay byte-identical: its shared-source ambiguity guard is untouched"
        );
    }

    /// Defect-2 regression (`InvalidDecisionRelation`, campaign-001 block-1
    /// sweep offset 26, seed 3157112932801185247, step 457, actor P0,
    /// `legal_action_count` 4, involving Cryptic Serpent): a later,
    /// otherwise-unrelated decision's actor-visible encoding must not fail
    /// merely because a still-pending spell-sourced (`home_zone:
    /// Zone::Stack`) cast trigger's producing spell has already departed
    /// the stack -- the same
    /// `spell_sourced_trigger_state_after_producer_departs_v1` fixture as
    /// `policy_observation_v6::tests::
    /// v6_spell_sourced_trigger_survives_producer_countered_while_still_pending`,
    /// exercised through both actor-visible encoders instead of the raw V6
    /// observation call.
    ///
    /// Root cause was never V4-specific: `encode_current_flat_action_slice_v4`
    /// calls `crate::rl::policy_observation_extensions_v6` directly (for its
    /// own decision-local-library/historical-source extension data), and
    /// both `flat_policy_observation_v3` (`flat_action_v3.rs`) and
    /// `flat_policy_observation_v4` (this file) call the identical shared
    /// `crate::rl::observe_policy_v6_unhashed_for_flat_policy` ->
    /// `build_policy_observation_v6` -> `policy_observation_extensions_with_text_v6`
    /// chain. That chain calls `rl.rs`'s `stack_source_ref` for every stack
    /// item, which calls `engine::validated_stack_item_target_spec` ->
    /// `validate_spell_stack_source` -> `validate_spell_source_contract_fields`
    /// -> `engine::validate_spell_sourced_trigger` -- the exact function
    /// fixed for defect 1 (see its doc comment). Because this per-item
    /// revalidation runs for the WHOLE stack on every later observation,
    /// not only when the stale trigger is about to resolve, a departed
    /// producer anywhere on the stack broke every subsequent decision's
    /// encoding under both V3 and V4 alike, confirmed below: no V4-only or
    /// V3-only file needed a change, so `flat_action_v3.rs` and every V3
    /// pinned file (`docs/research/phase1_v3_contract_frozen_pins_2026-09.md`)
    /// stay byte-identical.
    #[test]
    fn v3_and_v4_encode_a_later_decision_despite_a_still_pending_departed_producer_trigger() {
        let (state, chrysalis) =
            crate::policy_observation_v6::tests::spell_sourced_trigger_state_after_producer_departs_v1(
            );
        assert_eq!(
            state.stack.len(),
            1,
            "only the still-pending cast trigger, its producer already departed"
        );
        let session = FastActorSessionV1::from_v3_fixture_state(state);

        let mut v3_actions = vec![FlatActionCoreV1::default(); 128];
        let mut v3_refs = vec![FlatActionRefV2::default(); 256];
        let mut v3_objects = vec![FlatActionObjectV2::default(); 128];
        session
            .encode_current_flat_action_slice_v3(
                expected(&session),
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut v3_actions,
                    refs: &mut v3_refs,
                    objects: &mut v3_objects,
                },
            )
            .unwrap_or_else(|e| {
                panic!(
                    "V3 action-slice encoding must not fail on a departed-producer trigger: {e:?}"
                )
            });
        session
            .flat_policy_observation_v3(expected(&session))
            .unwrap_or_else(|e| {
                panic!("V3 policy observation must not fail on a departed-producer trigger: {e:?}")
            });

        let (v4_result, _objects) = encoded_v4(&session);
        assert!(v4_result.active_action_count > 0);
        session
            .flat_policy_observation_v4(expected(&session))
            .unwrap_or_else(|e| {
                panic!("V4 policy observation must not fail on a departed-producer trigger: {e:?}")
            });

        let _ = chrysalis;
    }

    /// Issue #674 regression: `Decision::ChooseTriggerMode` from either a
    /// ceased source (`cease_to_exist`) or a hidden library source
    /// (`shuffle_trigger_source_into_library_v1`) resolves through the frozen
    /// `source_contract` at `PendingTrigger { position: 0 }` in V4, while the
    /// frozen V3 path preserves its permanent fail-closed residuals
    /// (`InvalidActionReference` for ceased, `HiddenActionReference` for
    /// hidden).
    #[cfg(feature = "limited-fdn-fixtures")]
    #[test]
    fn v4_choose_trigger_mode_from_ceased_or_hidden_source_resolves_by_frozen_contract() {
        for (ceased, expected_v3_err) in [
            (true, FlatActionDecisionSliceErrorV1::InvalidActionReference),
            (false, FlatActionDecisionSliceErrorV1::HiddenActionReference),
        ] {
            let (mut state, stomper) = choose_trigger_mode_fixture_state_v1();
            if ceased {
                state.players[PlayerId::P0.index()]
                    .battlefield
                    .retain(|&id| id != stomper);
                {
                    let live = state.objects.get_mut(stomper);
                    live.zone = Zone::Graveyard;
                    live.zone_change_count += 1;
                }
                state.players[PlayerId::P0.index()].graveyard.push(stomper);
                assert!(crate::event::cease_to_exist(&mut state, stomper));
            } else {
                shuffle_trigger_source_into_library_v1(&mut state, stomper, PlayerId::P0);
            }
            assert!(crate::engine::pending_trigger_choose_mode_active_v1(&state));

            let mut session = FastActorSessionV1::from_v3_fixture_state(state);
            let expected_modes = match &session.current.as_ref().unwrap().origin_decision {
                PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                    Decision::ChooseTriggerMode { legal_modes, .. },
                )) => legal_modes.len(),
                other => panic!("expected ChooseTriggerMode, got {other:?}"),
            };
            assert!(
                expected_modes >= 2,
                "modal trigger fixture must retain at least two legal mode choices (got {expected_modes})"
            );

            let mut v3_actions = vec![FlatActionCoreV1::default(); 128];
            let mut v3_refs = vec![FlatActionRefV2::default(); 256];
            let mut v3_objects = vec![FlatActionObjectV2::default(); 128];
            assert_eq!(
                session
                    .encode_current_flat_action_slice_v3(
                        expected(&session),
                        &mut FlatActionDecisionSliceBuffersV2 {
                            actions: &mut v3_actions,
                            refs: &mut v3_refs,
                            objects: &mut v3_objects,
                        },
                    )
                    .unwrap_err(),
                expected_v3_err,
                "frozen V3 must preserve its fail-closed residual (ceased={ceased})"
            );

            let (result, objects) = encoded_v4(&session);
            assert_eq!(
                usize::try_from(result.active_action_count).unwrap(),
                expected_modes
            );
            let pending_rows: Vec<_> = objects
                .iter()
                .filter(|row| row.group == FlatActionObjectGroupV1::HistoricalPublicSource)
                .collect();
            assert_eq!(pending_rows.len(), 1);
            assert_eq!(pending_source_ordinals(&objects), vec![1]);
            assert_eq!(pending_rows[0].zone, flat_zone_v1(Zone::Battlefield));
            assert_eq!(
                objects.len(),
                1,
                "all mode choices share position 0's frozen row"
            );
            let decision = expected(&session);
            session
                .step(decision.episode_id, decision.step, 0)
                .expect("stepping untargeted mode 0 must push the trigger onto the stack cleanly");
        }
    }

    /// Issue #674 negative guard: `ActionSemanticV1::ChooseSpellMode` emitted
    /// during `pending_cast` (`Decision::ChooseSpellMode`) must never be
    /// rewritten by `frozen_pending_trigger_semantic_v4`, even if a hidden or
    /// ceased `pending_triggers[0]` is present in `state.engine`.
    #[cfg(feature = "limited-fdn-fixtures")]
    #[test]
    fn v4_choose_spell_mode_during_pending_cast_does_not_substitute_pending_trigger_source() {
        use crate::engine::{self, Action};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state_with_turn_authority};

        let (fixture_state, _source) = choose_trigger_mode_fixture_state_v1();
        let modal_trigger = fixture_state.engine.pending_triggers[0].clone();

        let mut state = ready_state_with_turn_authority(PlayerId::P0);
        put(&mut state, PlayerId::P0, "Myr Enforcer", Zone::Battlefield);
        put(&mut state, PlayerId::P1, "Myr Enforcer", Zone::Battlefield);
        put(&mut state, PlayerId::P0, "Forest", Zone::Library);
        let charm = put(&mut state, PlayerId::P0, "Piracy Charm", Zone::Hand);
        state.players[PlayerId::P0.index()].mana_pool[ManaColor::U.pool_index()] = 1;
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(charm)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseSpellMode {
                player: PlayerId::P0,
                spell,
                mode_count: 3,
                ..
            } if spell == charm
        ));
        assert!(state.engine.pending_cast.is_some());

        let hidden_extra = put(
            &mut state,
            PlayerId::P0,
            choose_trigger_mode_fixture_card_name_v1(),
            Zone::Battlefield,
        );
        let contract = crate::state::AbilitySourceContractV4::capture(&state, hidden_extra);
        shuffle_trigger_source_into_library_v1(&mut state, hidden_extra, PlayerId::P0);
        let mut synthetic = modal_trigger;
        synthetic.source = hidden_extra;
        synthetic.source_contract = Some(contract);
        synthetic.placement_ordered = true;
        state.engine.pending_triggers.push(synthetic);
        assert!(
            crate::trigger::pending_trigger_frozen_source_v4(
                &state,
                &state.engine.pending_triggers[0]
            ),
            "synthetic pending trigger must qualify as a hidden/ceased frozen source"
        );

        assert!(
            !crate::engine::pending_trigger_choose_mode_active_v1(&state),
            "pending_cast owns the active ChooseSpellMode decision"
        );
        let live_ref = crate::rl::card_ref(&state, charm).unwrap();
        let spell_candidate = ActionSemanticV1::ChooseSpellMode {
            actor: PlayerSeatV1::P0,
            source: live_ref,
            mode_index: 0,
            mode_count: 3,
        };
        assert_eq!(
            frozen_pending_trigger_semantic_v4(&state, spell_candidate.clone()),
            spell_candidate
        );

        let hidden_ref = crate::rl::card_ref(&state, hidden_extra).unwrap();
        assert_eq!(hidden_ref.zone, Zone::Library);
        let hidden_candidate = ActionSemanticV1::ChooseSpellMode {
            actor: PlayerSeatV1::P0,
            source: hidden_ref,
            mode_index: 0,
            mode_count: 3,
        };
        assert_eq!(
            frozen_pending_trigger_semantic_v4(&state, hidden_candidate.clone()),
            hidden_candidate,
            "while pending_cast is active, even a ChooseSpellMode matching pending_triggers[0].source must not be rewritten"
        );

        state.engine.pending_cast = None;
        state.engine.pending_triggers[0].placement_ordered = false;
        assert!(
            !crate::engine::pending_trigger_choose_mode_active_v1(&state),
            "unordered pending_triggers[0] is not yet at Decision::ChooseTriggerMode"
        );
        state.engine.pending_triggers[0].placement_ordered = true;
        assert!(
            crate::engine::pending_trigger_choose_mode_active_v1(&state),
            "once pending_cast is cleared and pending_triggers[0] is ordered, ChooseTriggerMode is active"
        );
        let ActionSemanticV1::ChooseSpellMode { source, .. } =
            frozen_pending_trigger_semantic_v4(&state, hidden_candidate)
        else {
            panic!("expected ChooseSpellMode");
        };
        assert_eq!(source.zone, Zone::Battlefield);
        assert_eq!(source.arena_id, hidden_extra.0);
        assert_eq!(source.card_db_id, contract.card_def);
        assert_eq!(source.zone_change_count, contract.zone_change_count);
    }

    /// #454 defect 3: a bounce land's "return a land you control" choice
    /// names the land as the pending effect's source and as a target.
    #[cfg(feature = "eternal-fixtures")]
    mod bounce_land_choice {
        use super::*;
        use crate::engine::{advance_until_decision, Action};
        use crate::flat_policy_v2::{
            flat_action_ref_projection_role_id_v2, FlatCompletedDungeonV2,
            FlatContextPathElementV2, FlatEffectSubtypeChangeV2, FlatObjectAbilityUseV2,
            FlatObjectCoreV2, FlatObjectGoadV2, FlatObjectGroupV2, FlatObjectSubtypeV2,
            FlatRelationV2, FlatScorerActionCoreV2, FlatScorerActionRefV2,
            FlatScoringOwnedBuffersV2,
        };
        use crate::flat_policy_v4::FlatDecisionEncoderV4;
        use crate::flat_policy_v5::FlatDecisionEncoderV5;
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::rl::TargetRefV1;
        use crate::state::GameState;

        /// Every registered land whose entry trigger is the shared
        /// `return_controlled_land` operation.
        const BOUNCE_LANDS: [&str; 8] = [
            "Azorius Chancery",
            "Boros Garrison",
            "Dimir Aqueduct",
            "Golgari Rot Farm",
            "Gruul Turf",
            "Orzhov Basilica",
            "Rakdos Carnarium",
            "Simic Growth Chamber",
        ];

        #[derive(Default)]
        struct ScorerRows {
            objects: Vec<FlatObjectCoreV2>,
            relations: Vec<FlatRelationV2>,
            object_subtypes: Vec<FlatObjectSubtypeV2>,
            ability_uses: Vec<FlatObjectAbilityUseV2>,
            goads: Vec<FlatObjectGoadV2>,
            completed_dungeons: Vec<FlatCompletedDungeonV2>,
            effect_subtype_changes: Vec<FlatEffectSubtypeChangeV2>,
            context_path_elements: Vec<FlatContextPathElementV2>,
            actions: Vec<FlatScorerActionCoreV2>,
            action_refs: Vec<FlatScorerActionRefV2>,
        }

        impl ScorerRows {
            fn buffers(&mut self) -> FlatScoringOwnedBuffersV2<'_> {
                FlatScoringOwnedBuffersV2 {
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
                }
            }
        }

        /// The land played beside one Island, stopped at its entry choice.
        fn bounce_choice_state(name: &str) -> (GameState, ObjectId, ObjectId) {
            let mut state = ready_state();
            let island = put(&mut state, PlayerId::P0, "Island", Zone::Battlefield);
            let land = put(&mut state, PlayerId::P0, name, Zone::Hand);
            let _ = advance_until_decision(&mut state);
            crate::engine::issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
            for _ in 0..16 {
                match advance_until_decision(&mut state) {
                    Decision::ChooseEffectTargets { legal_targets, .. } => {
                        assert_eq!(legal_targets.len(), 2, "{name}: the Island and itself");
                        return (state, island, land);
                    }
                    Decision::CastSpellOrPass { .. } => {
                        crate::engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                    }
                    other => panic!("{name}: expected the land choice, got {other:?}"),
                }
            }
            panic!("{name}: the land choice never arrived");
        }

        fn candidate_targeting(session: &FastActorSessionV1, object: ObjectId) -> u32 {
            let current = session.current.as_ref().unwrap();
            let index = current
                .candidates
                .iter()
                .position(|candidate| {
                    matches!(
                        &candidate.semantic,
                        ActionSemanticV1::ChooseEffectTarget {
                            target: TargetRefV1::Object { object: target },
                            ..
                        } if target.arena_id == object.0
                    )
                })
                .expect("a candidate targets the object");
            u32::try_from(index).unwrap()
        }

        fn assert_v4_slice_candidate(
            session: &FastActorSessionV1,
            index: u32,
            source_token: u32,
            target_token: u32,
        ) -> FlatActionDecisionBindingV3 {
            let mut actions = [FlatActionCoreV1::default(); 2];
            let mut refs = [FlatActionRefV2::default(); 4];
            let mut objects = [FlatActionObjectV2::default(); 3];
            let slice = session
                .encode_current_flat_action_slice_v4(
                    expected(session),
                    &mut FlatActionDecisionSliceBuffersV2 {
                        actions: &mut actions,
                        refs: &mut refs,
                        objects: &mut objects,
                    },
                )
                .unwrap();
            assert_eq!(slice.active_action_count, 2);
            assert_eq!(slice.active_ref_count, 4);
            assert_eq!(slice.active_object_count, 3);
            for (role, group, token) in [
                (
                    FlatActionRefRoleV1::Source,
                    FlatActionObjectGroupV1::HistoricalPublicSource,
                    source_token,
                ),
                (
                    FlatActionRefRoleV1::TargetObject,
                    FlatActionObjectGroupV1::SelfBattlefield,
                    target_token,
                ),
            ] {
                let reference = refs
                    .iter()
                    .find(|reference| reference.action_index == index && reference.role == role)
                    .unwrap();
                let object = objects[usize::from(reference.object_index)];
                assert_eq!(object.group, group, "candidate {index}, {role:?}");
                assert_eq!(object.card_token, token, "candidate {index}, {role:?}");
            }
            slice.binding
        }

        fn assert_scored_candidate(
            rows: &ScorerRows,
            index: u32,
            source_token: u32,
            target_token: u32,
        ) {
            let references: Vec<_> = rows
                .action_refs
                .iter()
                .filter(|reference| reference.action_index == index)
                .collect();
            assert_eq!(references.len(), 2, "candidate {index}");
            let model_index = |role, token| {
                let reference = references
                    .iter()
                    .find(|reference| {
                        reference.projection_role_id == flat_action_ref_projection_role_id_v2(role)
                    })
                    .expect("candidate must name both its source and target");
                let object = &rows.objects[usize::try_from(reference.model_object_index).unwrap()];
                assert_eq!(reference.card_token, token, "candidate {index}, {role:?}");
                assert_eq!(object.card_token, token, "candidate {index}, {role:?}");
                assert_eq!(object.group, FlatObjectGroupV2::SelfBattlefield);
                reference.model_object_index
            };
            let source = model_index(FlatActionRefRoleV1::Source, source_token);
            let target = model_index(FlatActionRefRoleV1::TargetObject, target_token);
            assert_eq!(source == target, source_token == target_token);
        }

        fn assert_returned(session: &FastActorSessionV1, returned: ObjectId, other: ObjectId) {
            assert_eq!(session.state.objects.get(returned).zone, Zone::Hand);
            assert_eq!(session.state.objects.get(other).zone, Zone::Battlefield);
        }

        #[test]
        fn eternal_actor_bounce_land_self_return_choice_encodes_and_applies() {
            let card_token =
                |name| flat_card_token_v2(crate::card_def::card_id_by_name(name).unwrap());
            let island_token = card_token("Island");
            for name in BOUNCE_LANDS {
                let (state, island, land) = bounce_choice_state(name);
                let source_token = card_token(name);

                for (target, other, target_token) in
                    [(land, island, source_token), (island, land, island_token)]
                {
                    let mut session = FastActorSessionV1::from_v3_fixture_state(state.clone());
                    let decision = expected(&session);
                    assert_eq!(decision.legal_action_count, 2, "{name}");
                    let mut rows = ScorerRows::default();
                    let scored = session
                        .encode_current_flat_scoring_decision_owned_v4(
                            decision,
                            &mut FlatDecisionEncoderV4::default(),
                            &mut rows.buffers(),
                        )
                        .unwrap_or_else(|error| panic!("{name}: V4 scorer: {error:?}"));
                    let index = candidate_targeting(&session, target);
                    assert_scored_candidate(&rows, index, source_token, target_token);
                    assert_eq!(
                        assert_v4_slice_candidate(&session, index, source_token, target_token),
                        scored.binding
                    );
                    let binding = session.kernel_search_action_token_v4(decision).unwrap();
                    session
                        .kernel_search_consume_v4(decision, binding, index)
                        .unwrap_or_else(|error| panic!("{name}: V4 step: {error:?}"));
                    assert_returned(&session, target, other);

                    let mut session = FastActorSessionV1::from_v5_fixture_state(state.clone());
                    let decision = expected(&session);
                    assert_eq!(decision.legal_action_count, 2, "{name}");
                    let binding = session
                        .encode_current_flat_scoring_decision_owned_v5(
                            decision,
                            &mut FlatDecisionEncoderV5::default(),
                            &mut rows.buffers(),
                        )
                        .unwrap_or_else(|error| panic!("{name}: V5 scorer: {error:?}"))
                        .binding;
                    let index = candidate_targeting(&session, target);
                    assert_scored_candidate(&rows, index, source_token, target_token);
                    session
                        .step_flat_action_v5(decision, binding, index)
                        .unwrap_or_else(|error| panic!("{name}: V5 step: {error:?}"));
                    assert_returned(&session, target, other);
                }
            }
        }
    }
}
