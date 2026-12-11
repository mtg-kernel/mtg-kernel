//! Standard spells from the December 2026 sample.
use crate::effect::{EffectCond, EffectOp, ObjectRef, PlayerRef, TargetRef};
use crate::state::Zone;

pub fn day_of_judgment() -> EffectOp {
    EffectOp::DestroyAllCreatures
}

pub fn lightning_helix() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DealDamage {
            target: TargetRef::Target(0),
            amount: 3,
        },
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 3,
        },
    ])
}

pub fn inevitable_defeat() -> EffectOp {
    // Capture the controller before the zone change resets it to the owner.
    let exile_and_drain = |player| {
        Box::new(EffectOp::Sequence(vec![
            EffectOp::MoveObject {
                object: ObjectRef::Target(0),
                to_zone: Zone::Exile,
            },
            EffectOp::LoseLife { player, amount: 3 },
            EffectOp::GainLife {
                player: PlayerRef::Controller,
                amount: 3,
            },
        ]))
    };
    EffectOp::Conditional {
        cond: EffectCond::TargetControlledByController(0),
        then: exile_and_drain(PlayerRef::Controller),
        else_: exile_and_drain(PlayerRef::Opponent),
    }
}
