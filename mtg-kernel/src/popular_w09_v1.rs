//! Two-player card programs for the December 2026 extension, lane 09.

use crate::card_def::{CardType, TargetSpec, CARD_DEFS};
use crate::effect::{EffectContinuation, EffectFrame, EffectOp, ExecCtx, ObjectRef, PlayerRef};
use crate::eternal_cards_v1::{self, EternalOpV1};
use crate::ids::{ObjectId, PlayerId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, Target, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    JoltedAwake,
    PayEnergyAndReturn,
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(self, Self::JoltedAwake)
    }
}

fn op(leaf: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW09V1(leaf)))
}

pub fn jolted_awake() -> EffectOp {
    op(OpV1::JoltedAwake)
}

fn jolted_candidate(state: &GameState, player: PlayerId, id: ObjectId) -> bool {
    state.objects.try_get(id).is_some_and(|card| {
        let def = &CARD_DEFS[usize::from(card.card_def)];
        card.zone == Zone::Graveyard
            && card.owner == player
            && !card.v4.is_token
            && card.spell_copy_origin.is_none()
            && (def.has_type(CardType::Artifact)
                || crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(def))
    })
}

/// Narrow the optional graveyard slot at announcement and on rechecking the spell.
pub(crate) fn filter_graveyard_targets(
    state: &GameState,
    card_def: u16,
    controller: PlayerId,
    legal: &mut Vec<Target>,
) {
    if (CARD_DEFS[usize::from(card_def)].spell_effect)() == Some(jolted_awake()) {
        legal.retain(|target| matches!(target, Target::Object(id) if jolted_candidate(state, controller, *id)));
    }
}

fn jolted_cost(ctx: &ExecCtx, state: &GameState) -> Option<u16> {
    let Target::Object(id) = *ctx.targets.first()? else {
        return None;
    };
    (ctx.target_incarnation_matches(0, state) && jolted_candidate(state, ctx.controller, id))
        .then(|| crate::engine::object_mana_value(state, id))
}

fn choose(continuation: &mut EffectContinuation, path: Vec<u16>, options: Vec<EffectOp>) {
    continuation.frames.push(EffectFrame::Program {
        op: EffectOp::Choice {
            controller: PlayerRef::Controller,
            options,
        },
        path,
    });
}

pub(crate) fn drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    leaf: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    let ctx = &continuation.ctx;
    match leaf {
        OpV1::JoltedAwake => {
            let cost = jolted_cost(ctx, state);
            if !ctx.targets.is_empty() && cost.is_none() {
                return Ok(false);
            }
            crate::effect::execute(
                &EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::GainEnergy {
                    amount: 2,
                })),
                ctx,
                state,
            );
            // Even paying zero is optional. With no target there is no payment.
            if cost
                .is_some_and(|mv| eternal_cards_v1::energy(state, ctx.controller) >= u32::from(mv))
            {
                choose(
                    continuation,
                    path,
                    vec![op(OpV1::PayEnergyAndReturn), EffectOp::Sequence(vec![])],
                );
            }
        }
        other => execute(other, ctx, state),
    }
    Ok(false)
}

pub(crate) fn execute(leaf: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match leaf {
        OpV1::PayEnergyAndReturn => {
            let Some(cost) = jolted_cost(ctx, state) else {
                return;
            };
            let Some(remaining) =
                eternal_cards_v1::energy(state, ctx.controller).checked_sub(u32::from(cost))
            else {
                return;
            };
            state.eternal_v1.get_or_insert_with(Default::default).energy[ctx.controller.index()] =
                remaining;
            crate::effect::execute(
                &EffectOp::MoveObject {
                    object: ObjectRef::Target(0),
                    to_zone: Zone::Battlefield,
                },
                ctx,
                state,
            );
        }
        OpV1::JoltedAwake => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
    }
}

const fn trigger(condition: TriggerCondition, effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect,
    }
}

fn shinobi_discard() -> EffectOp {
    // Combat damage to a player in a two-player game can only hit the opponent.
    EffectOp::DiscardCards {
        player: PlayerRef::Opponent,
        count: 2,
    }
}

const SHINOBI: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::DealsCombatDamageToPlayer,
    shinobi_discard,
)];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        "Okiba-Gang Shinobi" => &SHINOBI,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    triggers_for(name)
        .iter()
        .any(|def| (def.effect)() == *effect)
        .then_some(TargetSpec::None)
}
