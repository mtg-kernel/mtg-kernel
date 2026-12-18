//! Ordinary CR 514 cleanup. Only the current step is retained, never a private
//! historical world or a disposed-stack outcome. The active player's hand is
//! bound only while the actual discard decision is outstanding.
use super::*;
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StateV1(Option<CleanupV1>);
impl StateV1 {
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}
impl Hash for StateV1 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        if let Some(value) = &self.0 {
            b"ordinary-cleanup-current/v1".hash(h);
            value.hash(h);
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanupV1 {
    turn: u32,
    active: PlayerId,
    end_step: u64,
    phase: PhaseV1,
    stage_index: u64,
    hand: Vec<(ObjectId, u32)>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum PhaseV1 {
    Discard,
    Expiration,
    Priority,
    GameOver,
    Finished,
    EndedByTimeStop,
    /// Completion of the empty-stack pass round without an earlier End marker.
    /// This is not a retroactive beginning-of-step occurrence.
    EndCompleted,
}
/// Scalar native transition evidence only. No hand, object or world is retained.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageV1 {
    turn: u32,
    active: PlayerId,
    end_step: u64,
    phase: PhaseV1,
}

impl StageV1 {
    pub(crate) fn opens_priority(&self) -> bool {
        self.phase == PhaseV1::Priority
    }
}

fn terminal(phase: PhaseV1) -> bool {
    matches!(
        phase,
        PhaseV1::Finished | PhaseV1::EndedByTimeStop | PhaseV1::GameOver
    )
}

fn set_phase(state: &mut GameState, phase: PhaseV1) -> Result<(), String> {
    let index = u64::try_from(state.engine.event_history.len())
        .map_err(|_| "ordinary cleanup stage exceeds u64")?;
    let saved = state
        .engine
        .ordinary_cleanup_v1
        .0
        .as_mut()
        .ok_or("ordinary cleanup is absent")?;
    saved.phase = phase;
    saved.stage_index = index;
    let stage = StageV1 {
        turn: saved.turn,
        active: saved.active,
        end_step: saved.end_step,
        phase,
    };
    state
        .engine
        .event_history
        .push(CommittedEvent::OrdinaryCleanupStageV1 { stage })
        .defer_crossing_v1();
    Ok(())
}
fn validate_stages(state: &GameState) -> Result<Option<(usize, &StageV1)>, String> {
    use crate::event_history_v1::EventKindV1;
    if state
        .engine
        .event_log
        .iter()
        .any(|event| matches!(event, CommittedEvent::OrdinaryCleanupStageV1 { .. }))
    {
        return Err("ordinary cleanup stage escaped its native history".into());
    }
    let mut last: Option<(usize, &StageV1)> = None;
    let mut end_step = None;
    let mut turn = None;
    for (index, event) in state
        .engine
        .event_history
        .scan_for_v1(&[
            EventKindV1::BeginningEndStep,
            EventKindV1::LifeLossTurnBeganV1,
            EventKindV1::OrdinaryCleanupStageV1,
        ])
        .iter()
        .enumerate()
    {
        match event {
            CommittedEvent::BeginningEndStep { active_player, .. } => {
                end_step = Some((index, *active_player));
            }
            CommittedEvent::LifeLossTurnBeganV1 {
                turn: occurrence,
                active_player,
            } => {
                turn = Some((*occurrence, *active_player));
                end_step = None;
            }
            CommittedEvent::OrdinaryCleanupStageV1 { stage } => {
                let end = usize::try_from(stage.end_step)
                    .map_err(|_| "ordinary cleanup End entry exceeds usize")?;
                if stage.phase == PhaseV1::EndCompleted {
                    if end != index {
                        return Err(
                            "ordinary cleanup completed End changed its own occurrence".into()
                        );
                    }
                    end_step = Some((index, stage.active));
                }
                if (end >= index && stage.phase != PhaseV1::EndCompleted)
                    || end_step != Some((end, stage.active))
                    || turn.is_some_and(|turn| turn != (stage.turn, stage.active))
                {
                    return Err("ordinary cleanup stage borrowed a foreign native End step".into());
                }
                if let Some((_, previous)) = last {
                    if (previous.turn, previous.active, previous.end_step)
                        == (stage.turn, stage.active, stage.end_step)
                    {
                        if !matches!(
                            (previous.phase, stage.phase),
                            (
                                PhaseV1::EndCompleted,
                                PhaseV1::Discard | PhaseV1::Expiration
                            ) | (PhaseV1::Discard, PhaseV1::Expiration)
                                | (
                                    PhaseV1::Expiration,
                                    PhaseV1::Priority | PhaseV1::GameOver | PhaseV1::Finished
                                )
                                | (
                                    PhaseV1::Priority,
                                    PhaseV1::Discard
                                        | PhaseV1::Expiration
                                        | PhaseV1::EndedByTimeStop
                                )
                        ) {
                            return Err("ordinary cleanup stage sequence changed".into());
                        }
                    } else if !terminal(previous.phase)
                        || !matches!(
                            stage.phase,
                            PhaseV1::Discard | PhaseV1::Expiration | PhaseV1::EndCompleted
                        )
                        || previous.end_step >= stage.end_step
                    {
                        return Err("ordinary cleanup did not close its preceding step".into());
                    }
                } else if !matches!(
                    stage.phase,
                    PhaseV1::Discard | PhaseV1::Expiration | PhaseV1::EndCompleted
                ) {
                    return Err("ordinary cleanup did not begin with its discard obligation".into());
                }
                if stage.phase == PhaseV1::EndedByTimeStop
                    && !matches!(
                        state.engine.event_history.get(index + 1),
                        Some(CommittedEvent::TimeStopJournalV1 { .. })
                    )
                {
                    return Err(
                        "ordinary cleanup end-turn replacement lost its native disposal outcome"
                            .into(),
                    );
                }
                last = Some((index, stage));
            }
            _ => {}
        }
    }
    Ok(last)
}
fn current_hand(state: &GameState, player: PlayerId) -> Vec<(ObjectId, u32)> {
    state.players[player.index()]
        .hand
        .iter()
        .map(|&id| (id, state.objects.get(id).zone_change_count))
        .collect()
}
fn needs_fdn_cleanup(state: &GameState) -> bool {
    cfg!(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )) || state.engine.active_replacements.iter().any(|replacement| {
        matches!(
            replacement.kind,
            event::ReplacementEffectKind::ExileIfDiesUntilEndOfTurnV1 { .. }
        )
    })
}

// A creature can lose its last point of toughness in 514.2. Match the
// recipients used by checked_effective_pt, including the incarnation for
// single-object effects. The normal SBA check decides who actually dies
// after damage and all the bonuses have gone away together.
fn has_expiring_toughness_bonus(state: &GameState) -> bool {
    state
        .engine
        .until_end_of_turn
        .iter()
        .any(|effect| match effect {
            UntilEndOfTurnEffect::ResolvedObjectEffect {
                object_id,
                object_zone_change_count,
                toughness,
                ..
            } if *toughness > 0 => state.objects.try_get(*object_id).is_some_and(|object| {
                object.zone == Zone::Battlefield
                    && object.zone_change_count == *object_zone_change_count
            }),
            UntilEndOfTurnEffect::ResolvedSetEffect {
                object_ids,
                toughness,
                ..
            } if *toughness > 0 => object_ids.iter().any(|&id| {
                state
                    .objects
                    .try_get(id)
                    .is_some_and(|object| object.zone == Zone::Battlefield)
            }),
            _ => false,
        })
}

pub(super) fn needs_stages(state: &GameState) -> bool {
    // Check the raw hand size. Even the ability removing the limit can
    // expire in 514.2. Necromancy's sacrifice or an Aura losing its legal
    // host when Life or Coating ends can open priority even with seven
    // cards or fewer. Check the hand limit again after priority (514.3a).
    #[cfg(feature = "eternal-fixtures")]
    if state.eternal_v1.as_ref().is_some_and(|eternal| {
        !eternal.c5c.instant_casts.is_empty()
            || !eternal.p2c.life_lands.is_empty()
            || !eternal.s1b.artifact_until.is_empty()
            // Rancor can lose its creature when a copy or animation ends.
            // Utopia Sprawl can lose its Forest when Vision Charm or
            // Navigator's Compass wears off.
            // A phased-out host takes its Aura with it.
            || eternal
                .c5c
                .woodland_copies
                .iter()
                .chain(eternal.c8b.saheeli_copies.iter().map(|copy| &copy.host))
                .chain(eternal.e5a.animated.iter().filter_map(|(host, effect)| {
                    effect.current(state).then_some(host)
                }))
                .chain(eternal.p1a.land_types.iter().filter_map(|change| {
                    (change.turn == crate::eternal_legacy_e9a_v1::TurnV1::now(state))
                        .then_some(&change.land)
                }))
                .chain(eternal.s1d.extra_land_types.iter().filter_map(|change| {
                    (change.turn == crate::eternal_sideboard_s1d_v1::TurnV1::now(state))
                        .then_some(&change.land)
                }))
                .any(|link| {
                    state.objects.try_get(link.object).is_some_and(|host| {
                        host.zone == Zone::Battlefield
                            && host.zone_change_count == link.zone_change_count
                    })
                })
            // Inside Out can keep a creature alive. Pairs of switches
            // on the same incarnation cancel.
            || (!eternal.pf2c.pt_switches.is_empty()
                && battlefield_objects(state)
                    .any(|id| crate::eternal_pauper_pf2c_v1::is_pt_switched(state, id)))
    }) {
        return true;
    }
    if needs_fdn_cleanup(state) {
        return true;
    }
    if state.players[state.active_player.index()].hand.len() <= 7 {
        // In Standard and later catalogs, check for deaths and illegal
        // attachments in 514.3a after bonuses and animations expire. Keep
        // the base Pauper history unchanged for Basilisk Gate.
        return cfg!(feature = "standard-magezero-fixtures")
            && (has_expiring_toughness_bonus(state)
                || crate::standard_cards_v1::has_expiring_crew(state)
                || battlefield_objects(state)
                    .filter_map(|id| state.objects.try_get(id))
                    // Vinestalk's 3/3 effect can outlast the attacking land.
                    .any(|object| {
                        object.v4.temporary_base_pt_v1.is_some()
                            || animation_expires_at_cleanup(object)
                            // Tough Cookie stores its animation on the target artifact.
                            || object.v4.creature_upgrade.as_ref().is_some_and(|upgrade| {
                                upgrade.temporary_creature.is_some()
                            })
                    }));
    }
    // Standard and its successors also keep temporary effects and
    // discard observers in catalog-specific records (Crew, Woodland).
    // In the base catalog, preserve the original pending discard and
    // history when there is no 514.2 work to defer. Never inspect the
    // identities of hidden cards to decide whether to stage a discard.
    cfg!(feature = "standard-magezero-fixtures")
        || !state.engine.until_end_of_turn.is_empty()
        || !state.engine.active_replacements.is_empty()
        || state
            .engine
            .exile_play_permissions
            .iter()
            .any(|permission| !permission.survives_cleanup(state.active_player))
        || state
            .players
            .iter()
            .any(|player| player.poison_prevention_v1.0)
        || state.objects.iter().any(|(_, object)| {
            object.damage != 0
                || object.v4.deathtouch_damage
                || object.v4.temporary_base_pt_v1.is_some()
                || object.v4.skrelv_grants_v1.is_some()
                || object.v4.melira_protection_v1.is_some()
                || object.v4.animation_timestamp.is_some()
        })
}

/// FDN and Fiery already showed the pre-expiration state at discard.
pub(crate) fn newly_staged_discard(state: &GameState) -> bool {
    state
        .engine
        .pending_discard
        .as_ref()
        .is_some_and(|pending| owns_discard(state, pending))
        && !needs_fdn_cleanup(state)
}

/// The original Pauper scorers learned on the post-expiration board at a
/// discard. Build their inputs from that board before deriving effective
/// characteristics. Never run a cleanup, advance a meter or alter the live
/// decision on behalf of a scorer.
pub(crate) fn pauper_scoring_view(state: &GameState) -> Option<Box<GameState>> {
    if cfg!(feature = "limited-fdn-fixtures") || !newly_staged_discard(state) {
        return None;
    }
    let mut view = Box::new(state.clone());
    clear_cleanup_characteristics_v1(&mut view);
    view.engine.until_end_of_turn.clear();
    clear_cleanup_prevention_and_land_count_v1(&mut view);
    view.engine
        .exile_play_permissions
        .retain(|grant| grant.survives_cleanup(state.active_player));
    Some(view)
}

pub(super) fn discard_count(state: &GameState) -> usize {
    let player = state.active_player;
    let excess = state.players[player.index()].hand.len().saturating_sub(7);
    if excess == 0 || event::niv_mizzet_visionary_removes_hand_limit_v1(state, player) {
        return 0;
    }
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_cards_v1::no_maximum_hand_size(state, player) {
        return 0;
    }
    excess
}
fn last_end_step(state: &GameState) -> Option<usize> {
    let index = state.engine.event_history.iter().rposition(|event| {
        matches!(event, CommittedEvent::BeginningEndStep { .. })
            || matches!(event, CommittedEvent::OrdinaryCleanupStageV1 { stage }
                    if stage.phase == PhaseV1::EndCompleted)
    })?;
    if !is_end_origin(state, index, state.active_player)
        || state
            .engine
            .event_history
            .iter()
            .skip(index + 1)
            .any(|event| matches!(event, CommittedEvent::LifeLossTurnBeganV1 { .. }))
    {
        return None;
    }
    Some(index)
}

fn is_end_origin(state: &GameState, index: usize, active: PlayerId) -> bool {
    match state.engine.event_history.get(index) {
        Some(CommittedEvent::BeginningEndStep { active_player, .. }) => *active_player == active,
        Some(CommittedEvent::OrdinaryCleanupStageV1 { stage }) => {
            stage.phase == PhaseV1::EndCompleted
                && stage.active == active
                && stage.turn == state.turn_key_v1()
                && usize::try_from(stage.end_step).ok() == Some(index)
        }
        _ => false,
    }
}

pub(crate) fn validate(state: &GameState) -> Result<(), String> {
    let latest = validate_stages(state)?;
    let Some(saved) = state.engine.ordinary_cleanup_v1.0.as_ref() else {
        // A direct low-level Cleanup setup has no native End-step entry. An
        // actual issued ordinary Cleanup cannot erase its transient owner.
        // Finished+None exists only inside the uninterrupted drive-to-next-step
        // loop. No decision can expose it in that Cleanup or its preceding End.
        // GameOver retains its owner rather than reopening any continuation.
        if latest.is_some_and(|(_, stage)| {
            !terminal(stage.phase)
                || stage.phase == PhaseV1::GameOver
                || (stage.phase == PhaseV1::Finished
                    && matches!(state.step, Step::End | Step::Cleanup)
                    && stage.active == state.active_player
                    && last_end_step(state).is_some_and(|end| {
                        // In Eternal the stage's turn label has no independent
                        // turn marker. This End still binds it until upkeep.
                        usize::try_from(stage.end_step).ok() == Some(end)
                            && (stage.turn == state.turn_key_v1()
                                || !state.engine.event_history[end + 1..]
                                    .iter()
                                    .any(|row| matches!(row, CommittedEvent::UpkeepBegan { .. })))
                    }))
        }) {
            return Err("ordinary cleanup current native stage was erased".into());
        }
        return Ok(());
    };
    if !latest.is_some_and(|(index, stage)| {
        u64::try_from(index).ok() == Some(saved.stage_index)
            && (stage.turn, stage.active, stage.end_step, stage.phase)
                == (saved.turn, saved.active, saved.end_step, saved.phase)
            && !matches!(stage.phase, PhaseV1::Finished | PhaseV1::EndedByTimeStop)
    }) {
        return Err("ordinary cleanup current phase differs from its native transition".into());
    }
    if !state.engine.time_stop_v1.is_empty()
        || saved.turn != state.turn_key_v1()
        || saved.active != state.active_player
        || state.step != Step::Cleanup
        || usize::try_from(saved.end_step).ok() != last_end_step(state)
        || !is_end_origin(state, saved.end_step as usize, saved.active)
    {
        return Err("ordinary cleanup changed its current turn or native end-step entry".into());
    }
    match saved.phase {
        PhaseV1::Discard => {
            let pending = state
                .engine
                .pending_discard
                .as_ref()
                .ok_or("ordinary cleanup discard was erased")?;
            if saved.hand != current_hand(state, saved.active)
                || pending.resume != DiscardResume::None
                || pending.player != saved.active
                || pending.count == 0
                || usize::try_from(pending.count).ok() != Some(discard_count(state))
                || state.engine.pending_effect.is_some()
                || state.engine.pending_cast.is_some()
                || state.engine.pending_activation.is_some()
                || !state.stack.is_empty()
            {
                return Err(
                    "ordinary cleanup discard lost its exact current hand obligation".into(),
                );
            }
        }
        PhaseV1::Expiration => {
            if !saved.hand.is_empty()
                || state.engine.pending_discard.is_some()
                || discard_count(state) != 0
                || !state.stack.is_empty()
                || state.engine.pending_effect.is_some()
                || state.engine.pending_cast.is_some()
                || state.engine.pending_activation.is_some()
                || state.engine.priority_passes != [false, false]
            {
                return Err("ordinary cleanup expiration preceded its hand discard".into());
            }
        }
        PhaseV1::Priority => {
            if !saved.hand.is_empty() {
                return Err("ordinary cleanup retained a completed hand binding".into());
            }
        }
        PhaseV1::Finished | PhaseV1::EndedByTimeStop | PhaseV1::EndCompleted => {
            return Err("ordinary cleanup retained a closed stage".into())
        }
        PhaseV1::GameOver => {
            if !saved.hand.is_empty() || check_game_over(state).is_none() {
                return Err("ordinary cleanup game-over stage changed".into());
            }
        }
    }
    Ok(())
}

/// Export rebuilds both hands, including the opponent's anonymous slots.
/// This binding duplicates the whole active hand in zone order. It conveys
/// no independent knowledge about any particular card.
pub(crate) fn bind_exported_hand(native: &GameState, out: &mut GameState) -> Result<(), String> {
    let Some(stage) = &native.engine.ordinary_cleanup_v1.0 else {
        return Ok(());
    };
    // Never turn stale native evidence into a valid new discard.
    validate(native)?;
    if stage.phase == PhaseV1::Discard {
        let hand = current_hand(out, stage.active);
        let saved = out
            .engine
            .ordinary_cleanup_v1
            .0
            .as_mut()
            .ok_or("export lost cleanup")?;
        saved.hand = hand;
    }
    validate(out)
}

/// The only new hidden references are current hand incarnations. They are
/// released immediately after the answer, so later unknown current slots can
/// still be sampled using the existing lawful slot permutation.
pub(crate) fn conflicts(state: &GameState, pool: &[ObjectId]) -> bool {
    state
        .engine
        .ordinary_cleanup_v1
        .0
        .as_ref()
        .is_some_and(|saved| {
            saved.hand.iter().any(|(id, generation)| {
                pool.contains(id) && state.objects.get(*id).zone_change_count == *generation
            })
        })
}
/// Both the discard prompt and the return from its answer precede drive's
/// expiration pass. A stopped drive can still have the same saved phase.
pub(crate) fn awaiting_expiration(state: &GameState) -> bool {
    state
        .engine
        .ordinary_cleanup_v1
        .0
        .as_ref()
        .is_some_and(|saved| matches!(saved.phase, PhaseV1::Discard | PhaseV1::Expiration))
}
pub(crate) fn at_priority(state: &GameState) -> bool {
    state
        .engine
        .ordinary_cleanup_v1
        .0
        .as_ref()
        .is_some_and(|saved| saved.phase == PhaseV1::Priority)
}
pub(crate) fn owns_discard(state: &GameState, pending: &PendingDiscard) -> bool {
    state
        .engine
        .ordinary_cleanup_v1
        .0
        .as_ref()
        .is_some_and(|saved| saved.phase == PhaseV1::Discard)
        && pending.resume == DiscardResume::None
}
pub(crate) fn validate_discard(state: &GameState, pending: &PendingDiscard) -> Result<(), String> {
    validate(state)?;
    if !owns_discard(state, pending) || state.engine.pending_discard.as_ref() != Some(pending) {
        return Err("ordinary cleanup discard is not the current native decision".into());
    }
    Ok(())
}

pub(crate) fn begin(state: &mut GameState) -> Result<(), String> {
    if state.step != Step::End
        || !state.engine.ordinary_cleanup_v1.is_empty()
        || !state.engine.time_stop_v1.is_empty()
        || !state.stack.is_empty()
        || state.engine.priority_passes != [true, true]
        || state.engine.pending_discard.is_some()
        || !state.engine.pending_triggers.is_empty()
        || state.pending_legend_rule_v1.is_some()
        || state.engine.pending_effect.is_some()
        || state.engine.pending_cast.is_some()
        || state.engine.pending_activation.is_some()
        || state.engine.pending_spell_copy.is_some()
        || state.engine.pending_optional_cost.is_some()
        || state.engine.pending_optional_cost_sacrifice.is_some()
    {
        return Err("ordinary cleanup lost its actual completed End step".into());
    }
    if !open_cleanup(state)? {
        return Ok(());
    }
    state.step = Step::Cleanup;
    empty_mana(state);
    start_discard(state)
}

/// A discard with nothing to expire can still produce a Madness offer.
/// Start tracking 514.3a only once a trigger actually exists. Whether a
/// hidden card has madness cannot change the preceding public decision.
pub(super) fn after_unstaged_discard(state: &mut GameState) -> Result<(), String> {
    if state.step != Step::Cleanup
        || state.engine.pending_triggers.is_empty()
        || state.engine.halted.is_some()
        || crate::step_bound_v1::work_exceeded_v1(state)
        || !state.engine.time_stop_v1.is_empty()
    {
        return Ok(());
    }
    if !state.engine.ordinary_cleanup_v1.is_empty() {
        return Err("ordinary cleanup discard already had an owner".into());
    }
    if open_cleanup(state)? {
        // The short path has already done its (empty) expiration and
        // collected discard triggers. Do not run either operation twice.
        set_phase(state, PhaseV1::Expiration)?;
        if !crate::step_bound_v1::work_exceeded_v1(state) {
            set_phase(state, PhaseV1::Priority)?;
        }
    }
    Ok(())
}

fn open_cleanup(state: &mut GameState) -> Result<bool, String> {
    let end_step = match last_end_step(state) {
        Some(index) => index,
        None if !cfg!(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        )) || !needs_fdn_cleanup(state) =>
        {
            // Default games omit the marker. A Standard or Eternal setup
            // can also start in End. Bind the completed pass round without
            // inventing an earlier BeginningEndStep or relaxing FDN checks.
            let index = state.engine.event_history.len();
            let stage = StageV1 {
                turn: state.turn_key_v1(),
                active: state.active_player,
                end_step: u64::try_from(index)
                    .map_err(|_| "ordinary cleanup completion exceeds u64")?,
                phase: PhaseV1::EndCompleted,
            };
            if state
                .engine
                .event_history
                .push(CommittedEvent::OrdinaryCleanupStageV1 { stage })
                .is_err()
            {
                // The stage receipt is the crossing: no cleanup owner, hand
                // capture or discard follows it; the advance loop's next
                // pass settles it.
                return Ok(false);
            }
            index
        }
        None => return Err("ordinary cleanup has no actual beginning End step".into()),
    };
    state.engine.ordinary_cleanup_v1 = StateV1(Some(CleanupV1 {
        turn: state.turn_key_v1(),
        active: state.active_player,
        end_step: u64::try_from(end_step).map_err(|_| "ordinary cleanup entry exceeds u64")?,
        phase: PhaseV1::Expiration,
        stage_index: 0,
        hand: Vec::new(),
    }));
    Ok(true)
}
fn start_discard(state: &mut GameState) -> Result<(), String> {
    // The completed End/cleanup priority window belongs to the previous
    // boundary. Preserve the ordinary step-entry reset before a discard DTO
    // is exposed; this does not grant priority during CR 514.1/514.2.
    reset_priority(state);
    let count = discard_count(state);
    let player = state.active_player;
    if count > 0 {
        let count = u32::try_from(count).map_err(|_| "ordinary cleanup discard exceeds u32")?;
        let hand = current_hand(state, player);
        state
            .engine
            .ordinary_cleanup_v1
            .0
            .as_mut()
            .ok_or("ordinary cleanup is absent")?
            .hand = hand;
        state.engine.pending_discard = Some(PendingDiscard {
            player,
            count,
            resume: DiscardResume::None,
        });
        crate::engine::record_unbound_discard_owner_v1(state, None);
        set_phase(state, PhaseV1::Discard)
    } else {
        set_phase(state, PhaseV1::Expiration)
    }
}
pub(crate) fn answer_discard(state: &mut GameState, chosen: Vec<ObjectId>) -> Result<(), String> {
    let pending = state
        .engine
        .pending_discard
        .as_ref()
        .ok_or("ordinary cleanup discard was erased")?;
    validate_discard(state, pending)?;
    if chosen.len() != pending.count as usize
        || chosen
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != chosen.len()
        || chosen
            .iter()
            .any(|id| !state.players[pending.player.index()].hand.contains(id))
    {
        return Err("ordinary cleanup discard answer changed".into());
    }
    state.engine.pending_discard = None;
    if cfg!(feature = "eternal-fixtures") {
        commit_discarded_cards(state, &chosen);
    } else {
        for id in chosen {
            // A discard may be the crossing: no further discard follows.
            if crate::step_bound_v1::crossed_v1(state).is_err() {
                return Ok(());
            }
            commit_discarded_card(state, id);
        }
    }
    // Nor any capture clear or stage receipt after it.
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return Ok(());
    }
    state
        .engine
        .ordinary_cleanup_v1
        .0
        .as_mut()
        .ok_or("ordinary cleanup is absent")?
        .hand
        .clear();
    set_phase(state, PhaseV1::Expiration)
}
pub(crate) fn drive(state: &mut GameState) -> Result<bool, String> {
    if state
        .engine
        .ordinary_cleanup_v1
        .0
        .as_ref()
        .is_none_or(|saved| saved.phase != PhaseV1::Expiration)
    {
        return Ok(false);
    }
    validate(state)?;
    // Each stage may carry the interval past the bound: settle and stop
    // before the next expiration, collection or phase change.
    if super::stop_at_crossing_v1(state) {
        return Ok(true);
    }
    // Match discard triggers while the 514.1 sources still exist (for
    // example, Shifting Woodland copying Tourach). Preserve queued Madness
    // offers and wait until after expiration for SBAs and trigger placement.
    if !state.engine.event_log.is_empty() {
        let captured = trigger::capture_triggers_without_sba(state);
        if super::stop_at_crossing_v1(state) || state.engine.halted.is_some() {
            return Ok(true);
        }
        state.engine.pending_triggers.extend(captured);
    }
    expire_cleanup_effects_v1(state).map_err(|_| "ordinary cleanup expiration failed")?;
    if super::stop_at_crossing_v1(state) {
        return Ok(true);
    }
    let waiting = state.engine.pending_triggers.clone();
    let (waiting, sba_changed, triggered) =
        trigger::collect_and_process_with_sba_result_v1(state, waiting);
    if super::stop_at_crossing_v1(state) {
        return Ok(true);
    }
    state.engine.pending_triggers = waiting;
    if check_game_over(state).is_some() {
        set_phase(state, PhaseV1::GameOver)?;
    } else if sba_changed
        || triggered
        || state.pending_legend_rule_v1.is_some()
        || !state.engine.pending_triggers.is_empty()
    {
        set_phase(state, PhaseV1::Priority)?;
        // The stage receipt may be the crossing: nothing changes after it.
        if super::stop_at_crossing_v1(state) {
            return Ok(true);
        }
        reset_priority(state);
    } else {
        set_phase(state, PhaseV1::Finished)?;
        if super::stop_at_crossing_v1(state) {
            return Ok(true);
        }
        state.engine.ordinary_cleanup_v1 = StateV1::default();
    }
    Ok(true)
}
pub(crate) fn repeat(state: &mut GameState) -> Result<(), String> {
    validate(state)?;
    if !at_priority(state)
        || !state.stack.is_empty()
        || state.engine.priority_passes != [true, true]
        || !state.engine.pending_triggers.is_empty()
        || state.pending_legend_rule_v1.is_some()
    {
        return Err("ordinary repeated cleanup lost its completed priority window".into());
    }
    empty_mana(state);
    start_discard(state)
}
/// Called only by the exact native Time Stop resolution, after its original
/// full stack/source validation. This scalar closure grants no disposal authority.
pub(super) fn replaced_by_time_stop(state: &mut GameState) -> Result<(), String> {
    if state.engine.ordinary_cleanup_v1.is_empty() {
        return Ok(());
    }
    if !at_priority(state) {
        return Err("end-turn replaced an unfinished ordinary discard".into());
    }
    set_phase(state, PhaseV1::EndedByTimeStop)?;
    // A crossing stage receipt leaves the owner as it stood; the caller stops.
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return Ok(());
    }
    state.engine.ordinary_cleanup_v1 = StateV1::default();
    Ok(())
}
fn empty_mana(state: &mut GameState) {
    for player in &mut state.players {
        player.mana_pool = [0; 6];
        player.restricted_mana_pool.0.clear();
    }
    #[cfg(feature = "popular-202612-fixtures")]
    crate::popular_w03_v1::after_pool_clear(state, Step::Cleanup);
}
