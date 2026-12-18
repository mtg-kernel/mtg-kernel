//! Opt-in payment for an ordinary, untargeted, one-mana hand spell.
//!
//! The session binds the row to the issued cast, player and step. It stages
//! that CastSpell on a disposable world and calls here *before* advancing.
//! No offer or prepared payment is part of a saved game.
//!
//! Supports printed {1} or one colored pip, paid with one ordinary floating
//! unit or one legal single-yield tap. Reject special cost and source
//! profiles as a whole, so a partial menu cannot silently choose a plan.

use super::spell_costs_v1::{self, PreparedSpellPaymentV1, SelectedSpellManaCostsV1};
use super::{
    card_def, mana, step_bound_v1, CastMethodV4, CastMode, GameState, ManaColor, ObjectId,
    PendingCast, PlayerId, SpellCastRouteV4, TargetSpec, Zone,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Tap {
        source: ObjectId,
        zone_change_count: u32,
        color: ManaColor,
    },
    Floating {
        color: ManaColor,
    },
}

const UNSUPPORTED: &str = "manual payment requires a plain untargeted one-mana hand cast and unrestricted single-unit mana";

fn staged_cast(state: &GameState) -> Result<&PendingCast, String> {
    let engine = &state.engine;
    if step_bound_v1::work_exceeded_v1(state)
        || engine.halted.is_some()
        || state.mandatory_loop_draw_v1.is_some()
        || !matches!(
            engine.event_history.issuance_v1(),
            step_bound_v1::IssuanceV1::Unissued
        )
        || engine.pending_discard.is_some()
        || engine.pending_activation.is_some()
        || engine.pending_effect.is_some()
    {
        return Err("manual payment requires a live, newly staged cast".into());
    }
    let cast = engine.pending_cast.as_ref().ok_or("no staged hand cast")?;
    let def = card_def::CARD_DEFS
        .get(cast.source_contract.card_def as usize)
        .ok_or(UNSUPPORTED)?;
    let unit = match (def.cost.pips, def.cost.generic, def.cost.x_count) {
        ([], 1, 0) => true,
        ([mana::Pip::Colored(color)], 0, 0) => *color != ManaColor::C,
        _ => false,
    };
    if cast.controller != state.priority_player
        || cast.source_contract.cast_method != CastMethodV4::Normal
        || cast.origin_zone != Zone::Hand
        || cast.source_contract.spell_cast_origin.map(|o| o.route) != Some(SpellCastRouteV4::Hand)
        || cast.target_spec != TargetSpec::None
        || cast.cast_mode != Some(CastMode::Normal)
        || cast.mode_chosen != Some(0)
        || cast.kicked != Some(false)
        || cast.optional_additional_cost_paid != Some(false)
        || cast.additional_cost_discarded.as_deref() != Some(&[])
        || cast.selected_x_v59() != Some(0)
        || cast.hand_free_cast_v1.is_some()
        || cast.omniscience_v1.is_some()
        || cast.sphinx_lore_v1.is_some()
        || cast.greatwurm_v1.is_some()
        || cast.mandatory_additional_cost.is_some()
        || def.alt_cost.is_some()
        || def.kicker_cost.is_some()
        || def.additional_cost.is_some()
        || def.optional_additional_cost.is_some()
        || super::has_spell_form_choice(def)
        || !unit
    {
        return Err(UNSUPPORTED.into());
    }
    Ok(cast)
}

// Only a semantic row crosses the engine boundary. Rebuild the alternatives
// even on commit, without using caller-supplied ids to index the world.
pub(super) struct Selection {
    requested: Option<Choice>,
    offered: Vec<Choice>,
}

impl Selection {
    pub(super) fn choose(
        &mut self,
        state: &GameState,
        player: PlayerId,
        selected: &SelectedSpellManaCostsV1,
        (increase, reduction): (u32, u32),
        automatic: &mut mana::PaymentPlan,
    ) -> Option<()> {
        let [cost] = selected.costs.as_slice() else {
            return None;
        };
        let cast = state.engine.pending_cast.as_ref()?;
        let def = card_def::CARD_DEFS.get(cast.source_contract.card_def as usize)?;
        let (pips, generic) = selected.total_mana_cost(0, state, increase, reduction);
        if *cost != def.cost
            || pips.as_slice() != cost.pips
            || generic != u32::from(cost.generic)
            || !selected.component_groups.is_empty()
            || selected.delve
            || selected.convoke
            || selected.improvise
            || selected.no_mana
            || selected.teamwork.is_some()
            || selected.replicate.is_some()
            || selected.splice
            || selected.any_mana_type
            || selected.tinybones_mana_v72.is_some()
            || crate::eternal_sideboard_s1f_v1::any_color_spending(state)
        {
            return None;
        }
        let plans = unit_plans(state, player, cost)?;
        // Refuse a profile whose normal quote used a resource outside this
        // representation. A manual request can never fall back to that quote.
        if !plans.iter().any(|(_, plan)| plan == &*automatic) {
            return None;
        }
        if let Some(requested) = self.requested {
            *automatic = plans
                .into_iter()
                .find(|(choice, _)| *choice == requested)?
                .1;
        } else {
            self.offered = plans.into_iter().map(|(choice, _)| choice).collect();
        }
        Some(())
    }
}

// Solve for exactly one resource at a time. In particular, do not let a
// floating unit take precedence over an untapped source of the same color.
fn unit_plans(
    state: &GameState,
    player: PlayerId,
    cost: &mana::Cost,
) -> Option<Vec<(Choice, mana::PaymentPlan)>> {
    let payer = &state.players[player.index()];
    if !payer.restricted_mana_pool.is_empty() {
        return None;
    }
    let mut plans = Vec::new();
    for color in ManaColor::ALL {
        if payer.mana_pool[color.pool_index()] != 0 {
            let mut pool = [0; 6];
            pool[color.pool_index()] = 1;
            if let Some(plan) = mana::solve(cost, 0, pool, &[]) {
                plans.push((Choice::Floating { color }, plan));
            }
        }
    }
    let sources = mana::gather_sources(player, state);
    for &source in &payer.battlefield {
        let (legal, replaced) = super::mana_activation_choices_v1(player, source, state);
        if !replaced.is_empty() {
            return None;
        }
        let candidate = sources.iter().find(|s| s.id == source);
        if legal.is_empty() && candidate.is_none() {
            continue;
        }
        let candidate = candidate?;
        let def = crate::full_text_v1::mana_definition(state, source)?;
        if candidate.yield_per_tap != 1
            || !def.is_automatic_payment_mana_source()
            || !def.restricted_mana_abilities.is_empty()
            || !def.additional_mana_abilities.is_empty()
            || legal != candidate.choices
        {
            return None;
        }
        #[cfg(feature = "eternal-fixtures")]
        if !super::available_land_type_mana_choices_v1(player, source, state).is_empty()
            || crate::eternal_pauper_e6b_v1::tap_bonus(state, source, true) != [0; 6]
        {
            return None;
        }
        let zone_change_count = state.objects.get(source).zone_change_count;
        for color in legal {
            let single = mana::ManaSource {
                choices: vec![color],
                ..candidate.clone()
            };
            if let Some(plan) = mana::solve(cost, 0, [0; 6], &[single]) {
                plans.push((
                    Choice::Tap {
                        source,
                        zone_change_count,
                        color,
                    },
                    plan,
                ));
            }
        }
    }
    Some(plans)
}

fn quote(
    state: &GameState,
    cast: &PendingCast,
    selection: &mut Selection,
    meter: &step_bound_v1::PreviewMeterV1,
) -> Result<PreparedSpellPaymentV1, String> {
    // This also authenticates the caster, the unique stack placeholder and
    // its exact source. Never skip a remaining target, X or cost prompt.
    if super::pending_cast_action_stage_metered(state, cast, meter)?
        != super::PendingCastActionStage::AwaitEngineAdvance
    {
        return Err(UNSUPPORTED.into());
    }
    spell_costs_v1::prepare_with_selection_v1(
        state,
        cast,
        CastMethodV4::Normal,
        &[],
        meter,
        Some(selection),
    )
    .ok_or_else(|| format!("{UNSUPPORTED} (unavailable or stale payment)"))
}

/// List pool debits by color, then untapped sources in battlefield order.
pub(crate) fn choices(state: &GameState) -> Result<Vec<Choice>, String> {
    let cast = staged_cast(state)?;
    let mut selection = Selection {
        requested: None,
        offered: Vec::new(),
    };
    quote(
        state,
        cast,
        &mut selection,
        &step_bound_v1::PreviewMeterV1::detached(),
    )?;
    Ok(selection.offered)
}

/// On refusal, keep the world and open work interval intact. As in `step`,
/// a valid answer that crosses the work bound preserves the terminal for
/// the next advance.
pub(crate) fn commit(state: &mut GameState, choice: Choice) -> Result<(), String> {
    let cast = staged_cast(state)?;
    let mut copy = state.clone();
    let mut draft = step_bound_v1::enter_driver_world_v1(&mut copy);
    let mut selection = Selection {
        requested: Some(choice),
        offered: Vec::new(),
    };
    let meter = step_bound_v1::PreviewMeterV1::carried(&draft);
    let payment = quote(&draft, cast, &mut selection, &meter);
    if meter.carry_to(&mut draft) {
        super::stop_crossed_at_v1(&mut draft, cast.spell);
    } else {
        let payment = payment?;
        // This replaces the pending-cast pass of the advance loop. Do not
        // start a new budget or consume the placeholder before that charge.
        if step_bound_v1::pass(&mut draft).is_none() {
            let pending = draft
                .engine
                .pending_cast
                .take()
                .expect("validated staged cast");
            let result = super::finalize_owned_cast(
                &mut draft,
                pending,
                CastMethodV4::Normal,
                Vec::new(),
                payment,
            );
            super::settle_admitted_v1(&mut draft, result)?;
        }
    }
    draft.adopt_into(state);
    Ok(())
}
