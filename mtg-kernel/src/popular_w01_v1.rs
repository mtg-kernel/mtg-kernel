//! December 2026 coverage, lane 1.
use crate::card_def::{card_id_by_name, TargetSpec};
use crate::effect::{CreatureFilter, EffectOp, ExecCtx, PlayerRef};
use crate::eternal_cards_v1::EternalOpV1;
use crate::ids::PlayerId;
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

const KIRK: &str = "Captain James T. Kirk";

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    ArmWarriors,
    DiscardBelowThreeQuests,
}

fn op(leaf: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW01V1(leaf)))
}

pub fn encampment() -> EffectOp {
    op(OpV1::ArmWarriors)
}

pub(crate) fn execute(leaf: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match leaf {
        OpV1::ArmWarriors => crate::popular_w10_v1::arm_attack_tokens(
            ctx,
            state,
            crate::popular_w10_v1::AttackTokensV1::TwoRedWarriors,
        ),
        OpV1::DiscardBelowThreeQuests => {
            let Some(source) = ctx.ability_source_contract else {
                return;
            };
            if crate::eternal_legacy_e8a_v1::statics::vial_charge(state, source) < 3 {
                crate::effect::execute(
                    &EffectOp::DiscardCards {
                        player: PlayerRef::Controller,
                        count: 1,
                    },
                    ctx,
                    state,
                );
            }
        }
    }
}

const fn triggered(condition: TriggerCondition, effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect,
    }
}

const KIRK_TRIGGERS: [TriggeredAbilityDef; 2] = [
    triggered(TriggerCondition::Etb, kirk),
    triggered(TriggerCondition::Attacks, kirk),
];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        KIRK => &KIRK_TRIGGERS,
        MISSION => &MISSION_TRIGGERS,
        _ => &[],
    }
}

const MISSION: &str = "Anthropological Mission";
const MISSION_TRIGGERS: [TriggeredAbilityDef; 1] =
    [triggered(TriggerCondition::CastNoncreatureSpell, mission)];

pub(crate) fn reads_counter_lki(name: &str) -> bool {
    name == MISSION
}

// Like Staff of the Storyteller, Mission uses the catalog's charge slot for
// named counters. Placement is incarnation-bound and observes replacements.
// Check the live count (or LKI) after the draw, even when it was replaced.
fn mission() -> EffectOp {
    EffectOp::Sequence(vec![
        crate::eternal_legacy_e7a_v1::blast_zone_charge_1(),
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        op(OpV1::DiscardBelowThreeQuests),
    ])
}

// The first three entries are the singleton modes. Each additional choice is
// a distinct subset, resolved in printed order as a single stack item.
fn kirk_modes() -> Vec<EffectOp> {
    let player = PlayerRef::Controller;
    [1, 2, 4, 3, 5, 6, 7]
        .into_iter()
        .map(|mask| {
            let mut steps = Vec::new();
            if mask & 1 != 0 {
                steps.push(EffectOp::DiscardCards { player, count: 1 });
                steps.push(EffectOp::DrawCards { player, count: 1 });
            }
            if mask & 2 != 0 {
                steps.push(EffectOp::CreateToken {
                    token_def: card_id_by_name("Officer Token").expect("Officer Token"),
                    controller: player,
                });
            }
            if mask & 4 != 0 {
                steps.push(EffectOp::PumpControlled {
                    filter: CreatureFilter::AnyControlled,
                    power: 1,
                    toughness: 0,
                    grant_haste: false,
                });
            }
            EffectOp::Sequence(steps)
        })
        .collect()
}

fn kirk() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: kirk_modes(),
    }
}

pub(crate) fn trigger_modes(name: &str, effect: &EffectOp) -> Option<Vec<(TargetSpec, EffectOp)>> {
    (name == KIRK && *effect == kirk()).then(|| {
        kirk_modes()
            .into_iter()
            .map(|mode| (TargetSpec::None, mode))
            .collect()
    })
}

/// Hand size matters only while announcing the trigger, never on resolution.
pub(crate) fn restrict_modes(
    state: &GameState,
    controller: PlayerId,
    effect: &EffectOp,
    modes: &mut Vec<(TargetSpec, EffectOp)>,
) {
    if modes.len() == 7 && !state.players[controller.index()].hand.is_empty() && *effect == kirk() {
        modes.truncate(3);
    }
}

pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    name == KIRK && kirk_modes().contains(effect)
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    (triggers_for(name)
        .iter()
        .any(|trigger| (trigger.effect)() == *effect)
        || delayed_effect_matches(name, effect))
    .then_some(TargetSpec::None)
}
