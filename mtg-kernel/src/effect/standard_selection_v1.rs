//! Public choices made while an effect resolves, with incarnation-bound candidates.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ObjectSelectionFilterV1 {
    Creature,
    CreatureOrPlaneswalker,
    UntappedArtifactOrCreature,
    AnotherCreatureFromCapturedSourceV1,
    /// A resolving choice of a card, not an announcement target.
    InstantOrSorcery,
    /// An artifact, instant or sorcery card in the chooser's own graveyard
    /// that can be cast as such a spell right now, paying its costs (Bilbo,
    /// Thief in the Night). Appended for the eternal catalog.
    CastableArtifactInstantOrSorceryV1,
    /// An artifact or creature (Phyrexian Metamorph's copy choice).
    /// Appended for the eternal catalog.
    ArtifactOrCreatureV1,
    /// A face-up artifact card the chooser owns in exile (Karn, the Great
    /// Creator's -2). Appended for the eternal catalog.
    OwnedFaceUpArtifactCardV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ObjectSelectionActionV1 {
    MoveTo(Zone),
    TapFiveThenTransformSource,
    CountersAndKeyword {
        counters: u8,
        keyword: Keywords,
    },
    SacrificeThenDrawAndMakeCapturedSourceUnblockableV1,
    SacrificeThenCounterCapturedSourceV1,
    /// Cast the selected card from the graveyard during this resolution,
    /// paying its costs (608.2g). The interpreter stages the cast.
    CastFromGraveyardV1,
    /// The resolving permanent spell enters as a copy of the selected
    /// permanent (Phyrexian Metamorph). Appended for the eternal catalog.
    EnterAsCopyV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjectSelectionRuleV1 {
    pub player: PlayerRef,
    pub zone: Zone,
    pub any_player: bool,
    pub filter: ObjectSelectionFilterV1,
    pub min: u8,
    pub max: u8,
    pub action: ObjectSelectionActionV1,
}

pub(crate) fn metamorph_copy_candidates(
    state: &GameState,
    player: PlayerId,
) -> Result<Vec<EffectObjectBinding>, String> {
    candidates(
        state,
        player,
        crate::eternal_vintage_v1::metamorph_copy_rule(),
        None,
        None,
    )
}

fn candidates(
    state: &GameState,
    player: PlayerId,
    rule: ObjectSelectionRuleV1,
    source: Option<crate::state::AbilitySourceContractV4>,
    resolving: Option<crate::ids::StackItemId>,
) -> Result<Vec<EffectObjectBinding>, String> {
    let exile = rule.filter == ObjectSelectionFilterV1::OwnedFaceUpArtifactCardV1;
    if exile != (rule.zone == Zone::Exile)
        || !matches!(rule.zone, Zone::Battlefield | Zone::Graveyard | Zone::Exile)
        || rule.min > rule.max
    {
        return Err("object selection requires a public zone and ordered bounds".into());
    }
    let instant_or_sorcery = rule.filter == ObjectSelectionFilterV1::InstantOrSorcery;
    if instant_or_sorcery
        && (rule.zone != Zone::Graveyard
            || rule.any_player
            || rule.min != 1
            || rule.max != 1
            || rule.action != ObjectSelectionActionV1::MoveTo(Zone::Hand))
    {
        return Err("instant-or-sorcery return requires one own graveyard card".into());
    }
    let graveyard_cast = rule.filter == ObjectSelectionFilterV1::CastableArtifactInstantOrSorceryV1;
    if graveyard_cast != (rule.action == ObjectSelectionActionV1::CastFromGraveyardV1)
        || (graveyard_cast
            && (rule.zone != Zone::Graveyard || rule.any_player || rule.min != 0 || rule.max != 1))
    {
        return Err(
            "a graveyard cast selects at most one card from the chooser's graveyard".into(),
        );
    }
    // A graveyard cast is staged while the interpreter holds the resolving
    // item outside the public stack (`resolution_cast_v1::stage`), and
    // `begin` sees that stack too. A suspended prompt and its answer see the
    // item back on the public stack, where it would make a spell that
    // targets a triggered ability (Consign to Memory) castable only there.
    // Judge castability on the stack the cast itself will see.
    let without_parent;
    let cast_view = match resolving.filter(|&parent| {
        graveyard_cast
            && state
                .stack
                .iter()
                .any(|item| item.v4.stack_item_id == parent)
    }) {
        Some(parent) => {
            let mut view = state.clone();
            view.stack.retain(|item| item.v4.stack_item_id != parent);
            without_parent = view;
            &without_parent
        }
        None => state,
    };
    let mut candidates = Vec::new();
    for owner in [PlayerId::P0, PlayerId::P1] {
        if !rule.any_player && owner != player {
            continue;
        }
        let objects = if rule.zone == Zone::Battlefield {
            &state.players[owner.index()].battlefield
        } else if exile {
            &state.exile
        } else {
            &state.players[owner.index()].graveyard
        };
        for &id in objects {
            let live = if instant_or_sorcery {
                state
                    .objects
                    .try_get(id)
                    .ok_or("instant-or-sorcery graveyard references absent object")?
            } else {
                state.objects.get(id)
            };
            if instant_or_sorcery
                && (live.zone != Zone::Graveyard
                    || live.owner != owner
                    || objects.iter().filter(|&&other| other == id).count() != 1)
            {
                return Err(
                    "instant-or-sorcery graveyard roster changed physical authority".into(),
                );
            }
            let creature = crate::engine::object_has_type(state, id, CardType::Creature);
            let matches = match rule.filter {
                ObjectSelectionFilterV1::UntappedArtifactOrCreature => {
                    !live.tapped
                        && (creature
                            || crate::engine::object_has_type(state, id, CardType::Artifact))
                }
                ObjectSelectionFilterV1::Creature => creature,
                ObjectSelectionFilterV1::CreatureOrPlaneswalker => {
                    creature || crate::engine::object_has_type(state, id, CardType::Planeswalker)
                }
                ObjectSelectionFilterV1::AnotherCreatureFromCapturedSourceV1 => {
                    let source =
                        source.ok_or("another-creature selection lost its captured source")?;
                    if live.zone != rule.zone || live.controller != player {
                        return Err(
                            "another-creature selection has malformed battlefield membership"
                                .into(),
                        );
                    }
                    creature
                        && !(id == source.source
                            && live.zone_change_count == source.zone_change_count)
                }
                ObjectSelectionFilterV1::InstantOrSorcery => {
                    crate::engine::object_has_type(state, id, CardType::Instant)
                        || crate::engine::object_has_type(state, id, CardType::Sorcery)
                }
                ObjectSelectionFilterV1::ArtifactOrCreatureV1 => {
                    creature || crate::engine::object_has_type(state, id, CardType::Artifact)
                }
                ObjectSelectionFilterV1::OwnedFaceUpArtifactCardV1 => {
                    live.zone == Zone::Exile
                        && live.owner == owner
                        && live.v4.face_down_v1.is_none()
                        && crate::card_def::CARD_DEFS[live.card_def as usize]
                            .has_type(CardType::Artifact)
                }
                ObjectSelectionFilterV1::CastableArtifactInstantOrSorceryV1 => {
                    live.zone == Zone::Graveyard
                        && live.owner == owner
                        && crate::engine::resolution_cast_v1::can_cast_from_graveyard_v1(
                            cast_view,
                            player,
                            EffectObjectBinding {
                                object: id,
                                expected_zone: Zone::Graveyard,
                                expected_zone_change_count: live.zone_change_count,
                            },
                        )
                }
            };
            if matches {
                candidates.push(EffectObjectBinding {
                    object: id,
                    expected_zone: rule.zone,
                    expected_zone_change_count: live.zone_change_count,
                });
            }
        }
    }
    if rule.action == ObjectSelectionActionV1::TapFiveThenTransformSource && candidates.len() < 5 {
        candidates.clear();
    }
    Ok(candidates)
}

fn validate_origin(
    state: &GameState,
    pending: &EffectContinuation,
    rule: ObjectSelectionRuleV1,
    path: &[u16],
) -> Result<(), String> {
    let root = validated_definition_owned_root_effect(state, pending)?;
    if rule.action == ObjectSelectionActionV1::SacrificeThenCounterCapturedSourceV1 {
        crate::high_society_hunter_v1::validate_source(
            state,
            pending
                .ctx
                .ability_source_contract
                .ok_or("Hunter selection lost original source")?,
        )?;
    }
    if !matches!(effect_op_at_structural_path(&root, path), Some(EffectOp::SelectObjectsV1 { rule: original }) if *original == rule)
    {
        return Err("object selection lost its definition-owned operation".into());
    }
    Ok(())
}

pub(super) fn begin(
    state: &GameState,
    pending: &mut EffectContinuation,
    rule: ObjectSelectionRuleV1,
    path: Vec<u16>,
) -> Result<(), String> {
    let player = pending.ctx.resolve_player(rule.player, state);
    let original_candidates = candidates(
        state,
        player,
        rule,
        pending.ctx.ability_source_contract,
        pending.ctx.stack_item_id,
    )?;
    let available = u16::try_from(original_candidates.len()).unwrap_or(u16::MAX);
    pending.choice = Some(PendingEffectChoice::SelectTargets {
        player,
        path: path.clone(),
        selected: Vec::new(),
        legal: original_candidates
            .iter()
            .copied()
            .map(|binding| EffectTargetCandidate {
                target: Target::Object(binding.object),
                expected_object: Some(binding),
            })
            .collect(),
        min_targets: u16::from(rule.min).min(available),
        max_targets: u16::from(rule.max).min(available),
        ordered: false,
        purpose: EffectTargetSelectionPurpose::SelectObjectsV1 {
            rule,
            original_candidates,
            canonical_path: path,
        },
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn validate_prompt(
    state: &GameState,
    pending: &EffectContinuation,
    rule: ObjectSelectionRuleV1,
    original: &[EffectObjectBinding],
    canonical_path: &[u16],
    chooser: PlayerId,
    path: &[u16],
    selected: &[EffectTargetCandidate],
    legal: &[EffectTargetCandidate],
    min: u16,
    max: u16,
    ordered: bool,
) -> Result<(), String> {
    validate_origin(state, pending, rule, path)?;
    let player = pending.ctx.resolve_player(rule.player, state);
    let current = candidates(
        state,
        player,
        rule,
        pending.ctx.ability_source_contract,
        pending.ctx.stack_item_id,
    )?;
    let available = u16::try_from(current.len()).unwrap_or(u16::MAX);
    if current != original
        || chooser != player
        || path != canonical_path
        || ordered
        || min
            != if rule.action == ObjectSelectionActionV1::TapFiveThenTransformSource
                && !selected.is_empty()
            {
                5
            } else {
                u16::from(rule.min).min(available)
            }
        || max != u16::from(rule.max).min(available)
    {
        return Err("object selection prompt metadata changed".into());
    }
    let all = selected
        .iter()
        .chain(legal)
        .map(|candidate| {
            candidate
                .expected_object
                .ok_or_else(|| "object selection missing incarnation".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    validate_exact_binding_permutation(original, &all, "object selection candidates")
}

pub(super) fn validate_answer(
    state: &GameState,
    pending: &EffectContinuation,
    rule: ObjectSelectionRuleV1,
    original: &[EffectObjectBinding],
    selected: &[EffectObjectBinding],
    path: &[u16],
) -> Result<(), String> {
    validate_origin(state, pending, rule, path)?;
    let player = pending.ctx.resolve_player(rule.player, state);
    if candidates(
        state,
        player,
        rule,
        pending.ctx.ability_source_contract,
        pending.ctx.stack_item_id,
    )? != original
        || selected.len() < usize::from(rule.min).min(original.len())
        || selected.len() > usize::from(rule.max).min(original.len())
    {
        return Err("object selection answer changed".into());
    }
    canonicalize_binding_subset(original, selected)?;
    Ok(())
}

pub(super) fn apply_selection(
    state: &mut GameState,
    pending: &EffectContinuation,
    rule: ObjectSelectionRuleV1,
    original: &[EffectObjectBinding],
    selected: &[EffectObjectBinding],
    path: &[u16],
) -> Result<(), String> {
    validate_answer(state, pending, rule, original, selected, path)?;
    match rule.action {
        ObjectSelectionActionV1::SacrificeThenDrawAndMakeCapturedSourceUnblockableV1 => {
            return Err("Gourmand cost requires the private removed-item owner".into());
        }
        ObjectSelectionActionV1::SacrificeThenCounterCapturedSourceV1 => {
            return Err("Hunter cost requires its genuine private resumed owner".into());
        }
        ObjectSelectionActionV1::CastFromGraveyardV1 => {
            return Err("a graveyard cast is staged by the resumable interpreter".into());
        }
        ObjectSelectionActionV1::TapFiveThenTransformSource => {
            if !selected.is_empty() {
                if selected.len() != 5 {
                    return Err("transformation requires exactly five tapped permanents".into());
                }
                for binding in selected {
                    event::try_propose_and_commit(state, event::ProposedEvent::tap(binding.object))
                        .map_err(BoundCrossedV1::into_native_v1)?;
                    #[cfg(test)]
                    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "Smithy tap loop");
                }
                super::execute(
                    &crate::standard_cards_v1::transform_source(),
                    &pending.ctx,
                    state,
                );
            }
        }
        ObjectSelectionActionV1::EnterAsCopyV1 => {
            if let Some(copied) = selected.first() {
                crate::eternal_vintage_v1::enter_as_copy(state, &pending.ctx, *copied);
            }
        }
        ObjectSelectionActionV1::MoveTo(zone) => event::propose_and_commit_batch(
            state,
            selected
                .iter()
                .map(|binding| event::ProposedEvent::zone_change(binding.object, zone))
                .collect(),
        ),
        ObjectSelectionActionV1::CountersAndKeyword { counters, keyword } => {
            for binding in selected {
                event::add_plus_one_counters(
                    state,
                    binding.object,
                    pending.ctx.controller,
                    i32::from(counters),
                )?;
                let timestamp = crate::engine::next_timestamp(state);
                state.engine.until_end_of_turn.push(
                    crate::engine::UntilEndOfTurnEffect::ResolvedObjectKeywordEffect {
                        object_id: binding.object,
                        object_zone_change_count: binding.expected_zone_change_count,
                        layer: crate::engine::Layers::ABILITY_ADDING,
                        timestamp,
                        duration: crate::engine::EffectDuration::EndOfTurn,
                        keywords: keyword,
                    },
                );
            }
        }
    }
    Ok(())
}

/// Six pairs preserve Gix's printed mode order; the caster selects a pair.
pub fn gix_command_pair(pair: u8) -> EffectOp {
    let boost = EffectOp::SelectObjectsV1 {
        rule: ObjectSelectionRuleV1 {
            player: PlayerRef::Controller,
            zone: Zone::Battlefield,
            any_player: true,
            filter: ObjectSelectionFilterV1::Creature,
            min: 0,
            max: 1,
            action: ObjectSelectionActionV1::CountersAndKeyword {
                counters: 2,
                keyword: Keywords::LIFELINK,
            },
        },
    };
    let destroy = EffectOp::DestroyCreaturesPowerAtMostV1 { power: 2 };
    let restore = EffectOp::SelectObjectsV1 {
        rule: ObjectSelectionRuleV1 {
            player: PlayerRef::Controller,
            zone: Zone::Graveyard,
            any_player: false,
            filter: ObjectSelectionFilterV1::Creature,
            min: 0,
            max: 2,
            action: ObjectSelectionActionV1::MoveTo(Zone::Hand),
        },
    };
    let sacrifice = EffectOp::SacrificeCreature {
        player: PlayerRef::Opponent,
        filter: CreatureSacrificeFilter::GreatestPower,
    };
    let modes = [boost, destroy, restore, sacrifice];
    let (a, b) = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)][usize::from(pair)];
    EffectOp::Sequence(vec![modes[a].clone(), modes[b].clone()])
}

pub fn gix_pair_1() -> EffectOp {
    gix_command_pair(1)
}
pub fn gix_pair_2() -> EffectOp {
    gix_command_pair(2)
}
pub fn gix_pair_3() -> EffectOp {
    gix_command_pair(3)
}
pub fn gix_pair_4() -> EffectOp {
    gix_command_pair(4)
}
pub fn gix_pair_5() -> EffectOp {
    gix_command_pair(5)
}

/// Authenticates a graveyard cast child (Bilbo) against its typed selection
/// answer: the definition-owned selection, its one selected card and the
/// child's permission.
pub(crate) fn validate_graveyard_cast_authorization(
    state: &GameState,
    pending: &EffectContinuation,
    rule: ObjectSelectionRuleV1,
    original: &[EffectObjectBinding],
    selected: &[EffectObjectBinding],
    path: &[u16],
    permission: crate::engine::resolution_cast_v1::ResolutionPermissionV1,
) -> Result<(), String> {
    validate_origin(state, pending, rule, path)?;
    if rule.action != ObjectSelectionActionV1::CastFromGraveyardV1
        || selected != [permission.card]
        || !original.contains(&permission.card)
        || permission.card.expected_zone != Zone::Graveyard
        || permission.land
        || permission.maximum_mana_value.is_some()
        || permission.controller != pending.ctx.resolve_player(rule.player, state)
    {
        return Err("graveyard cast answer does not authorize this child".into());
    }
    Ok(())
}

#[cfg(test)]
mod instant_or_sorcery_boundary_tests {
    use super::*;
    use crate::policy_observation_v6::tests::{put, ready_state};

    fn rule() -> ObjectSelectionRuleV1 {
        ObjectSelectionRuleV1 {
            player: PlayerRef::Controller,
            zone: Zone::Graveyard,
            any_player: false,
            filter: ObjectSelectionFilterV1::InstantOrSorcery,
            min: 1,
            max: 1,
            action: ObjectSelectionActionV1::MoveTo(Zone::Hand),
        }
    }

    /// Registered cards isolate the new physical selection predicate. This
    /// does not fabricate a definition-owned Inspiration continuation.
    #[test]
    fn registered_selection_boundary_filters_and_refuses_forged_rosters_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state();
            let instant = put(&mut state, actor, "Lightning Bolt", Zone::Graveyard);
            let sorcery = put(&mut state, actor, "Ponder", Zone::Graveyard);
            put(&mut state, actor, "Llanowar Elves", Zone::Graveyard);
            put(&mut state, actor, "Forest", Zone::Graveyard);
            let opposing = put(
                &mut state,
                actor.opponent(),
                "Lightning Bolt",
                Zone::Graveyard,
            );
            let expected = candidates(&state, actor, rule(), None, None).unwrap();
            assert_eq!(
                expected.iter().map(|b| b.object).collect::<Vec<_>>(),
                vec![instant, sorcery]
            );
            let restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert_eq!(
                candidates(&restored, actor, rule(), None, None).unwrap(),
                expected
            );
            for forgery in 0..4 {
                let mut altered = restored.clone();
                match forgery {
                    0 => altered.players[actor.index()].graveyard.push(opposing),
                    1 => altered.players[actor.index()].graveyard.push(instant),
                    2 => altered.objects.get_mut(instant).zone = Zone::Hand,
                    _ => altered.objects.get_mut(instant).owner = actor.opponent(),
                }
                let before = altered.clone();
                assert!(candidates(&altered, actor, rule(), None, None).is_err());
                assert_eq!(altered, before);
            }
            event::propose_and_commit(
                &mut state,
                event::ProposedEvent::zone_change(instant, Zone::Hand),
            );
            event::propose_and_commit(
                &mut state,
                event::ProposedEvent::zone_change(instant, Zone::Graveyard),
            );
            assert_ne!(
                candidates(&state, actor, rule(), None, None).unwrap(),
                expected,
                "returning card is a new incarnation"
            );
            let mut invalid = rule();
            invalid.min = 0;
            assert!(candidates(&state, actor, invalid, None, None).is_err());
        }
    }
}
