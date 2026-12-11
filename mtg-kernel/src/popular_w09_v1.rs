//! Two-player card programs for the December 2026 extension, lane 09.

use crate::card_def::TargetSpec;
use crate::effect::{EffectOp, PlayerRef};
use crate::state::Zone;
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};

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
