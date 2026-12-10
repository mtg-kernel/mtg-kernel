//! Standard spells from the December 2026 sample.
use crate::effect::{EffectOp, PlayerRef, TargetRef};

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
