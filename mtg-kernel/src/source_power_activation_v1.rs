//! Definition-owned, committed source-power authority. No field is added to
//! ordinary snapshots, and no receipt is emitted for predecessor abilities.
use crate::card_def::{CardType, CARD_DEFS};
use crate::effect::{EffectObjectBinding, EffectOp, ExecCtx};
use crate::event::{self, CommittedEvent, HistoricalDamageSourceV1, ProposedEvent};
use crate::event_history_v1::EventKindV1;
use crate::ids::{ObjectId, StackItemId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, StackItem, StackItemKind, Target, Zone};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;

pub(crate) mod bombardment;

fn is_program(effect: Option<&EffectOp>) -> bool {
    matches!(
        effect,
        Some(EffectOp::StandardV1(StandardOpV1::SourceLastPowerDamageV1))
    )
}

pub(crate) fn needs_stats(state: &GameState, object: ObjectId) -> bool {
    state.objects.try_get(object).is_some_and(|live| {
        CARD_DEFS
            .get(usize::from(live.card_def))
            .is_some_and(|def| {
                def.activated_abilities
                    .iter()
                    .any(|ability| is_program(Some(&(ability.effect)())))
            })
    })
}

pub(crate) fn capture_damage_source(
    state: &GameState,
    object: ObjectId,
) -> HistoricalDamageSourceV1 {
    HistoricalDamageSourceV1 {
        source: crate::state::AbilitySourceContractV4::capture(state, object),
        color_mask: crate::engine::object_color_mask(state, object),
        lifelink: crate::engine::has_effective_keyword(
            state,
            object,
            crate::card_def::Keywords::LIFELINK,
        ),
        deathtouch: crate::engine::has_effective_keyword(
            state,
            object,
            crate::card_def::Keywords::DEATHTOUCH,
        ),
        werewolf: crate::engine::has_effective_subtype(
            state,
            object,
            crate::card_def::Subtype::Werewolf,
        ),
    }
}

pub(crate) fn before_departure_with_pt(
    state: &mut GameState,
    source: ObjectId,
    frozen: Option<(i32, i32)>,
) -> crate::step_bound_v1::ChargeV1 {
    if !needs_stats(state, source) {
        return Ok(());
    }
    crate::creature_stats_lki_v1::record_creature_stats_lki_with_pt(state, source, frozen);
    let damage_source = capture_damage_source(state, source);
    state
        .engine
        .event_history
        .push(CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source })
}

/// Runs in the atomic payment/publication action. The existing departure
/// cache was sampled at the actual zone change, after mana payment. Freeze
/// it beside the complete finalized activation before handing out priority.
pub(crate) fn record_paid(state: &mut GameState, id: StackItemId) {
    let item = state
        .stack
        .iter()
        .find(|item| item.v4.stack_item_id == id)
        .unwrap();
    if !is_program(item.inline_effect.as_ref()) {
        return;
    }
    let source = item
        .v4
        .ability_source_contract
        .expect("paid source contract");
    let binding = EffectObjectBinding {
        object: source.source,
        expected_zone: source.zone,
        expected_zone_change_count: source.zone_change_count,
    };
    let (power, toughness) =
        crate::creature_stats_lki_v1::current_or_last_creature_stats(state, binding)
            .expect("source-sacrifice payment recorded exact departing creature stats");
    let damage_source = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourceDamageBeforeLeavingV1])
        .map(|(_, event)| event)
        .find_map(|event| match event {
            CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source }
                if damage_source.source == source =>
            {
                Some(*damage_source)
            }
            _ => None,
        })
        .expect("atomic source sacrifice captured historical damage characteristics");
    state
        .engine
        .event_history
        .push(CommittedEvent::SourcePowerActivationCommittedV1 {
            item: Box::new(item.clone()),
            power,
            toughness,
            damage_source,
        })
        .defer_crossing_v1();
}

/// The captured printed definition still selects this mandatory authority even
/// when a restored item erases its redundant inline program.
fn selected_definition_uses_program(item: &StackItem) -> bool {
    if item.kind != StackItemKind::ActivatedAbility {
        return false;
    }
    let Some(source) = item.v4.ability_source_contract else {
        return false;
    };
    let Some(index) = item.v4.activated_ability_index else {
        return false;
    };
    CARD_DEFS
        .get(usize::from(source.card_def))
        .and_then(|def| def.activated_abilities.get(usize::from(index)))
        .is_some_and(|ability| is_program(Some(&(ability.effect)())))
}

pub(crate) fn validate_item(state: &GameState, item: &StackItem) -> Result<(), String> {
    crate::gorehorn_damage_v1::validate_item(state, item)?;
    crate::equipment_damage_source_v4::validate_item(state, item)?;
    crate::fixed_source_damage_v3::validate_item(state, item)?;
    if !is_program(item.inline_effect.as_ref()) {
        if selected_definition_uses_program(item)
            || state
                .engine
                .event_history
                .of_kinds_v2(&[EventKindV1::SourcePowerActivationCommittedV1])
                .map(|(_, event)| event)
                .any(|event| {
                    matches!(event,
                CommittedEvent::SourcePowerActivationCommittedV1 { item: saved, .. }
                if saved.v4.stack_item_id == item.v4.stack_item_id)
                })
        {
            return Err(
                "source-power activation changed its selected definition-owned program".into(),
            );
        }
        return Ok(());
    }
    if state.engine.event_history.of_kinds_v2(&[EventKindV1::SourcePowerActivationFinishedV1]).map(|(_, event)| event).any(|event|matches!(event,
        CommittedEvent::SourcePowerActivationFinishedV1 {stack_item_id} if *stack_item_id==item.v4.stack_item_id)) {
        return Err("source-power activation was already finished".into());
    }
    if item.kind != StackItemKind::ActivatedAbility
        || state.engine.event_log.iter().any(|event| {
            matches!(
                event,
                CommittedEvent::SourcePowerActivationCommittedV1 { .. }
                    | CommittedEvent::SourceDamageBeforeLeavingV1 { .. }
            )
        })
    {
        return Err("source-power activation has invalid producer/log authority".into());
    }
    let mut receipts = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourcePowerActivationCommittedV1])
        .map(|(_, event)| event)
        .filter_map(|event| match event {
            CommittedEvent::SourcePowerActivationCommittedV1 {
                item: saved,
                power,
                toughness,
                damage_source,
            } if saved.v4.stack_item_id == item.v4.stack_item_id => {
                Some((saved, *power, *toughness, *damage_source))
            }
            _ => None,
        });
    let (saved, power, toughness, captured_damage_source) = receipts
        .next()
        .ok_or("source-power activation lost committed payment")?;
    if receipts.next().is_some()
        || !crate::effect::crystal_prevention_v1::source_power_payment_matches(state, item, saved)
    {
        return Err("source-power activation differs from its unique committed payment".into());
    }
    if state
        .stack
        .iter()
        .filter(|live| live.v4.stack_item_id == item.v4.stack_item_id)
        .count()
        != 1
    {
        return Err("source-power activation lacks unique live stack incarnation".into());
    }
    let source = item
        .v4
        .ability_source_contract
        .ok_or("source-power activation lost source")?;
    let captures = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourceDamageBeforeLeavingV1])
        .map(|(_, event)| event)
        .filter_map(|event| match event {
            CommittedEvent::SourceDamageBeforeLeavingV1 {
                damage_source: captured,
            } if captured.source.source == source.source
                && captured.source.zone_change_count == source.zone_change_count =>
            {
                Some(*captured)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if captures.as_slice() != [captured_damage_source] || captured_damage_source.source != source {
        return Err("historical damage source differs from committed departure".into());
    }
    if damage_source(state, item.source, item.v4.stack_item_id)? != captured_damage_source {
        return Err("historical damage source changed".into());
    }
    let entries = state
        .creature_stats_lki_v1
        .as_ref()
        .ok_or("source-power activation lost departure stats")?;
    let mut matches = entries.iter().filter(|entry| {
        entry.source.object == source.source
            && entry.source.zone_change_count == source.zone_change_count
    });
    let stats = matches
        .next()
        .ok_or("source-power activation lost exact departure stats")?;
    if matches.next().is_some()
        || (stats.power, stats.toughness) != (power, toughness)
        || source.zone != Zone::Battlefield
        || source.controller != item.controller
        || item
            .v4
            .paid_cost_refs
            .iter()
            .filter(|paid| paid.object == source.source)
            .count()
            != 1
    {
        return Err("source-power activation departure stats or source payment changed".into());
    }
    Ok(())
}

pub(crate) fn finish(state: &mut GameState, item: &StackItem) -> crate::step_bound_v1::ChargeV1 {
    #[cfg(test)]
    crate::step_bound_v1::late_reads_v1::note_if_crossed(state, "source power finish");
    if is_program(item.inline_effect.as_ref()) {
        state
            .engine
            .event_history
            .push(CommittedEvent::SourcePowerActivationFinishedV1 {
                stack_item_id: item.v4.stack_item_id,
            })?;
    }
    Ok(())
}

const SOURCE_POWER_KINDS: [EventKindV1; 3] = [
    EventKindV1::SourcePowerActivationCommittedV1,
    EventKindV1::SourceDamageBeforeLeavingV1,
    EventKindV1::SourcePowerActivationFinishedV1,
];
const SOURCE_POWER_WATCHED_KINDS: [EventKindV1; 4] = [
    EventKindV1::SourcePowerActivationCommittedV1,
    EventKindV1::SourceDamageBeforeLeavingV1,
    EventKindV1::SourcePowerActivationFinishedV1,
    EventKindV1::TimeStopJournalV1,
];
const PROOF_STRIDE: usize = 64;

pub(crate) struct SourcePowerProofV1 {
    closed_items: Vec<StackItemId>,
}

fn is_source_power_log_event(event: &CommittedEvent) -> bool {
    matches!(
        event,
        CommittedEvent::SourcePowerActivationCommittedV1 { .. }
            | CommittedEvent::SourceDamageBeforeLeavingV1 { .. }
            | CommittedEvent::SourcePowerActivationFinishedV1 { .. }
    )
}

pub(crate) fn validate_state(state: &GameState) -> Result<(), String> {
    crate::gorehorn_damage_v1::validate_state(state)?;
    crate::equipment_damage_source_v4::validate_state(state)?;
    crate::zul_ashur_v1::validate_state(state)?;
    crate::fixed_source_damage_v3::validate_state(state)?;
    let history = &state.engine.event_history;
    if !history.has_any(&SOURCE_POWER_KINDS) {
        return validate_own_full(state, false);
    }
    if let Some((from, summary)) = history.proof_memo_v1::<SourcePowerProofV1>(
        crate::event_history_v1::ProvedV1::SourcePowerActivation,
    ) {
        if history
            .range_v2(from..)
            .iter()
            .any(|event| SOURCE_POWER_WATCHED_KINDS.contains(&event.kind_v1()))
        {
            return validate_own_full(state, true);
        }
        let proved = validate_own_from_proof(state, from, &summary);
        #[cfg(test)]
        crate::event_history_v1::proof_tests_v1::assert_same(
            crate::event_history_v1::ProvedV1::SourcePowerActivation,
            &proved,
            &validate_own_full(state, false),
        );
        return proved;
    }
    validate_own_full(state, true)
}

fn validate_own_from_proof(
    state: &GameState,
    from: usize,
    summary: &std::sync::Arc<SourcePowerProofV1>,
) -> Result<(), String> {
    for item in &state.stack {
        if crate::gorehorn_damage_v1::validate_item(state, item).is_err()
            || crate::equipment_damage_source_v4::validate_item(state, item).is_err()
            || crate::fixed_source_damage_v3::validate_item(state, item).is_err()
            || is_program(item.inline_effect.as_ref())
            || selected_definition_uses_program(item)
            || summary.closed_items.contains(&item.v4.stack_item_id)
        {
            return validate_own_full(state, false);
        }
        if bombardment::selected(state, item) {
            if bombardment::departed_source(state, item).is_err() {
                return validate_own_full(state, false);
            }
        } else if !item.v4.bombardment_lki_v1.is_empty() {
            return validate_own_full(state, false);
        }
    }
    if state.engine.event_log.iter().any(is_source_power_log_event) {
        return validate_own_full(state, false);
    }
    let len = state.engine.event_history.len();
    if len.saturating_sub(from) >= PROOF_STRIDE {
        state.engine.event_history.set_proof_memo_v1(
            crate::event_history_v1::ProvedV1::SourcePowerActivation,
            len,
            std::sync::Arc::clone(summary),
        );
    }
    Ok(())
}

fn validate_own_full(state: &GameState, record_proof: bool) -> Result<(), String> {
    // The operation owns a mandatory payment receipt. Receipt presence cannot
    // decide whether its live activation is validated: deletion must refuse
    // before any action mutates priority, mana, targets or continuation state.
    for item in &state.stack {
        validate_item(state, item)?;
        if bombardment::selected(state, item) {
            bombardment::departed_source(state, item)?;
        } else if !item.v4.bombardment_lki_v1.is_empty() {
            return Err("Bombardment LKI marker belongs to a different native ability".into());
        }
    }
    if state.engine.event_log.iter().any(is_source_power_log_event) {
        return Err("historical activation authority appeared in transient event log".into());
    }
    // Each payment's completions by position, from one pass of the completions.
    let mut finished_at = std::collections::HashMap::<StackItemId, Vec<usize>>::new();
    for (at, event) in state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourcePowerActivationFinishedV1])
    {
        if let CommittedEvent::SourcePowerActivationFinishedV1 { stack_item_id } = event {
            finished_at.entry(*stack_item_id).or_default().push(at);
        }
    }
    let mut seen = Vec::new();
    let mut has_open = false;
    for (receipt_index, event) in state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourcePowerActivationCommittedV1])
    {
        let CommittedEvent::SourcePowerActivationCommittedV1 { item, .. } = event else {
            continue;
        };
        let id = item.v4.stack_item_id;
        if seen.contains(&id) {
            return Err("duplicate source-power activation receipt".into());
        }
        seen.push(id);
        let finishes = finished_at.get(&id).map_or(0, Vec::len);
        if finished_at
            .get(&id)
            .is_some_and(|at| at.iter().any(|at| *at < receipt_index))
        {
            return Err("source-power completion precedes its committed payment".into());
        }
        let live = state
            .stack
            .iter()
            .filter(|candidate| candidate.v4.stack_item_id == id)
            .collect::<Vec<_>>();
        let disposed = crate::engine::time_stop_v1::disposed(state, item)?;
        match (finishes, live.as_slice(), disposed) {
            (0, [candidate], false) => {
                validate_item(state, candidate)?;
                has_open = true;
            }
            (1, [], false) => {}
            (0, [], true) => {
                has_open = true;
            }
            _ => return Err("source-power activation ownership was erased or replayed".into()),
        }
    }
    if state.engine.event_history.of_kinds_v2(&[EventKindV1::SourcePowerActivationFinishedV1]).map(|(_, event)| event).any(|event|matches!(event,
        CommittedEvent::SourcePowerActivationFinishedV1 {stack_item_id} if !seen.contains(stack_item_id))) {
        return Err("source-power completion has no committed payment".into());
    }
    if record_proof
        && !has_open
        && !seen.is_empty()
        && !state
            .engine
            .event_history
            .has_any(&[EventKindV1::TimeStopJournalV1])
    {
        state.engine.event_history.set_proof_memo_v1(
            crate::event_history_v1::ProvedV1::SourcePowerActivation,
            state.engine.event_history.len(),
            std::sync::Arc::new(SourcePowerProofV1 { closed_items: seen }),
        );
    }
    Ok(())
}

/// Internal ephemeral proposals must refer to one actual committed payment.
/// No caller may supply mutable replacement facts beside an unrelated id.
pub(crate) fn damage_source(
    state: &GameState,
    source: ObjectId,
    id: StackItemId,
) -> Result<HistoricalDamageSourceV1, String> {
    if crate::drakuseth_damage_source_v76::has_publication(state, id) {
        return crate::drakuseth_damage_source_v76::damage_source(state, source, id);
    }
    if crate::effect::chandra_flameshaper_v1::has_damage_publication(state, id) {
        return crate::effect::chandra_flameshaper_v1::damage_source(state, source, id);
    }
    if crate::equipment_damage_source_v4::has_publication(state, id) {
        return crate::equipment_damage_source_v4::damage_source(state, source, id);
    }
    if crate::gorehorn_damage_v1::has_publication(state, id) {
        return crate::gorehorn_damage_v1::damage_source(state, id, source);
    }
    if crate::fixed_source_damage_v3::has_payment(state, id) {
        return crate::fixed_source_damage_v3::damage_source(state, source, id);
    }
    let mut receipts = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourcePowerActivationCommittedV1])
        .filter_map(|(index, event)| match event {
            CommittedEvent::SourcePowerActivationCommittedV1 {
                item,
                damage_source,
                ..
            } if item.v4.stack_item_id == id && item.source == source => {
                Some((index, *damage_source))
            }
            _ => None,
        });
    let (receipt_index, facts) = receipts
        .next()
        .ok_or("historical damage lost its committed activation")?;
    if receipts.next().is_some() {
        return Err("historical damage has duplicate committed activation".into());
    }
    let captures = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourceDamageBeforeLeavingV1])
        .filter_map(|(index, event)| match event {
            CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source }
                if damage_source.source.source == source
                    && damage_source.source.zone_change_count == facts.source.zone_change_count =>
            {
                Some((index, *damage_source))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let [(capture_index, captured)] = captures.as_slice() else {
        return Err("historical damage departure authority changed".into());
    };
    if *captured!=facts || *capture_index>=receipt_index || !state.engine.event_history.range_v2(*capture_index+1..receipt_index).iter().any(|event|matches!(event,
        CommittedEvent::ZoneChange {object,from:Zone::Battlefield,controller_before,..} if *object==source && *controller_before==facts.source.controller)) {
        return Err("historical damage lost committed departure ordering".into());
    }
    Ok(facts)
}

pub(crate) fn legal_targets(state: &GameState, facts: HistoricalDamageSourceV1) -> Vec<Target> {
    crate::engine::legal_targets_for_controller(
        crate::card_def::TargetSpec::CreatureOrPlaneswalker,
        &[],
        facts.source.controller,
        state,
    )
    .into_iter()
    .filter(|target| {
        let Target::Object(target) = *target else {
            return false;
        };
        !protected(state, facts, target)
            && !crate::source_type_hexproof_v1::protects_from_source(
                state,
                target,
                facts.source.controller,
                facts.source,
            )
            .unwrap_or(true)
            && !crate::standard_legends_v1::hexproof_from_historical_color(
                state,
                target,
                facts.color_mask,
                facts.source.controller,
            )
    })
    .collect()
}

pub(crate) fn protected(
    state: &GameState,
    facts: HistoricalDamageSourceV1,
    target: ObjectId,
) -> bool {
    state.objects.try_get(target).is_some_and(|object| {
        object.zone == Zone::Battlefield
            && (crate::engine::has_effective_keyword(
                state,
                target,
                crate::card_def::Keywords::PROTECTION_FROM_EVERYTHING,
            ) || crate::engine::has_effective_keyword(
                state,
                target,
                crate::card_def::Keywords::PROTECTION_FROM_MONOCOLORED,
            ) && (facts.color_mask & 0x1f).count_ones() == 1
                || crate::controlled_creature_grants_v1::protects_from_colors(
                    state,
                    target,
                    facts.color_mask,
                )
                || crate::standard_legends_v1::katilda_protected_from_historical(
                    state,
                    target,
                    facts.werewolf,
                )
                || (cfg!(feature = "eternal-fixtures")
                    && crate::eternal_cube_c9b_v1::protected_from_historical(state, target, facts)))
    })
}

pub(crate) fn current_targets(state: &GameState, source: ObjectId) -> Vec<Target> {
    legal_targets(state, capture_damage_source(state, source))
}

pub(crate) fn execute(ctx: &ExecCtx, state: &mut GameState) {
    let Some(Target::Object(target)) = ctx.targets.first().copied() else {
        return;
    };
    if !ctx.target_incarnation_matches(0, state)
        || state.objects.get(target).zone != Zone::Battlefield
        || !(crate::engine::object_has_type(state, target, CardType::Creature)
            || crate::engine::object_has_type(state, target, CardType::Planeswalker))
    {
        return;
    }
    let power = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::SourcePowerActivationCommittedV1])
        .map(|(_, event)| event)
        .find_map(|event| match event {
            CommittedEvent::SourcePowerActivationCommittedV1 { item, power, .. }
                if Some(item.v4.stack_item_id) == ctx.stack_item_id
                    && item.source == ctx.source
                    && item.controller == ctx.controller
                    && item.v4.ability_source_contract == ctx.ability_source_contract =>
            {
                Some(*power)
            }
            _ => None,
        })
        .expect("validated definition-owned source-power receipt")
        .max(0);
    if power > 0 {
        let mut proposal =
            crate::event::damage_from_exec_ctx_v1(ctx, Target::Object(target), power);
        if let ProposedEvent::Damage(damage) = &mut proposal {
            damage.historical_source = ctx.stack_item_id;
        }
        event::propose_and_commit(state, proposal);
    }
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[path = "source_power_activation_v1_legacy_tests.rs"]
mod legacy_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_def::card_id_by_name;
    use crate::ids::PlayerId;
    #[test]
    fn registered_elf_stats_boundary_is_incarnation_exact_and_old_path_emits_no_receipt() {
        // Registered stand-in verifies only existing stats/LKI mechanics.
        // It never pretends to be a printed Heartfire activation.
        for actor in [PlayerId::P0, PlayerId::P1] {
            let elf = card_id_by_name("Llanowar Elves").unwrap();
            let mut state = GameState::new_from_libraries_with_starting_player_v1(
                &[elf; 40],
                &[elf; 40],
                |id| CARD_DEFS[id as usize].object_name.into(),
                110_309,
                actor,
            );
            let source = state.players[actor.index()].library[0];
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            let binding = EffectObjectBinding {
                object: source,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: state.objects.get(source).zone_change_count,
            };
            assert!(!needs_stats(&state, source));
            event::add_plus_one_counters(&mut state, source, actor, 2).unwrap();
            crate::effect::install_temporary_boost(
                &mut state,
                binding,
                -5,
                0,
                crate::card_def::Keywords::NONE,
            );
            assert_eq!(
                crate::creature_stats_lki_v1::current_or_last_creature_stats(&state, binding),
                Some((-2, 3))
            );
            crate::creature_stats_lki_v1::record_creature_stats_lki(&mut state, source);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(source, Zone::Graveyard),
            );
            let encoded = serde_json::to_vec(&state).unwrap();
            state = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(
                crate::creature_stats_lki_v1::current_or_last_creature_stats(&state, binding),
                Some((-2, 3))
            );
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            event::add_plus_one_counters(&mut state, source, actor, 20).unwrap();
            assert_eq!(
                crate::creature_stats_lki_v1::current_or_last_creature_stats(&state, binding),
                Some((-2, 3))
            );
            assert!(state.engine.event_history.iter().all(|event| !matches!(
                event,
                CommittedEvent::SourcePowerActivationCommittedV1 { .. }
            )));
        }
    }
}
