//! Two-player card programs for the December 2026 extension, lane 09.

use crate::card_def::{CardType, TargetSpec, CARD_DEFS};
use crate::effect::EffectObjectBinding;
use crate::effect::{EffectContinuation, EffectFrame, EffectOp, ExecCtx, ObjectRef, PlayerRef};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::{self, EternalOpV1};
use crate::event::{self, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, Target, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    JoltedAwake,
    PayEnergyAndReturn,
    AviaryMechanic,
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(self, Self::JoltedAwake | Self::AviaryMechanic)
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
        OpV1::AviaryMechanic => {
            let bindings = aviary_candidates(state, ctx);
            if bindings.is_empty() {
                return Ok(false);
            }
            let choice = E3ChoiceV1 {
                kind: E3ChoiceKindV1::PopularW09V1(ChoiceV1::AviaryReturn),
                player: ctx.controller,
                candidates: bindings.iter().map(|b| Target::Object(b.object)).collect(),
                bindings,
                min: 0,
                max: 1,
                ordered: false,
                path,
                remaining: continuation.frames.clone(),
            };
            e3::offer(continuation, choice);
            return Ok(true);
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
        OpV1::JoltedAwake | OpV1::AviaryMechanic => {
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
        "Aviary Mechanic" => &AVIARY,
        "Hopeless Nightmare" => &NIGHTMARE,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    triggers_for(name)
        .iter()
        .any(|def| (def.effect)() == *effect)
        .then_some(TargetSpec::None)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChoiceV1 {
    AviaryReturn,
}

impl ChoiceV1 {
    pub(crate) fn chooser_private(&self) -> bool {
        false
    }

    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        crate::rl::TargetSelectionPurposeV4::PermanentSelection
    }
}

fn aviary_candidates(state: &GameState, ctx: &ExecCtx) -> Vec<EffectObjectBinding> {
    crate::eternal_legacy_e9a_v1::battlefield(state)
        .filter_map(|object| {
            let live = state.objects.get(object);
            // A blinked Mechanic is a different permanent even when its arena ID is reused.
            let same_source = object == ctx.source
                && ctx
                    .ability_source_contract
                    .is_none_or(|source| source.zone_change_count == live.zone_change_count);
            (live.controller == ctx.controller && !same_source).then_some(EffectObjectBinding {
                object,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: live.zone_change_count,
            })
        })
        .collect()
}

pub(crate) fn finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    kind: &ChoiceV1,
    bindings: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    match kind {
        ChoiceV1::AviaryReturn => {
            let ctx = &continuation.ctx;
            if choice.player != ctx.controller
                || bindings.len() > 1
                || choice.bindings != aviary_candidates(state, ctx)
            {
                return Err("Aviary Mechanic's return choice changed".into());
            }
            if let Some(selected) = bindings.first() {
                if !choice.bindings.contains(selected) {
                    return Err("Aviary Mechanic must return another permanent you control".into());
                }
                event::propose_and_commit(
                    state,
                    ProposedEvent::zone_change_preserving_known_identity(
                        selected.object,
                        Zone::Hand,
                    ),
                );
            }
        }
    }
    Ok(false)
}

fn aviary_mechanic() -> EffectOp {
    op(OpV1::AviaryMechanic)
}

const AVIARY: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, aviary_mechanic)];

fn nightmare_entry() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DiscardCards {
            player: PlayerRef::Opponent,
            count: 1,
        },
        EffectOp::LoseLife {
            player: PlayerRef::Opponent,
            amount: 2,
        },
    ])
}

fn nightmare_scry() -> EffectOp {
    EffectOp::Scry {
        player: PlayerRef::Controller,
        count: 2,
    }
}

const NIGHTMARE: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, nightmare_entry),
    TriggeredAbilityDef {
        home_zone: Zone::Graveyard,
        ..trigger(TriggerCondition::LeftBattlefieldToGraveyard, nightmare_scry)
    },
];

pub fn sacrifice_nightmare() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::SacrificeSourceV1))
}
