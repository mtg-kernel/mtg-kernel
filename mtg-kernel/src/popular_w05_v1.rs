//! Activated and triggered programs of the December challenge lands.
use crate::effect::{EffectOp, ExecCtx, ImpulseDuration};
use crate::eternal_cards_v1::EternalOpV1;
use crate::ids::{ObjectId, PlayerId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::GameState;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    // Multiple resolutions before the next cast all apply to the same spell.
    next_uncounterable: [bool; 2],
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.next_uncounterable == [false; 2]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    NextSpellUncounterable,
}

fn op(value: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW05V1(value)))
}

pub fn cori() -> EffectOp {
    EffectOp::ImpulseDraw {
        count: 1,
        duration: ImpulseDuration::UntilOwnersNextTurn,
    }
}

pub fn mistrise() -> EffectOp {
    op(OpV1::NextSpellUncounterable)
}

pub(crate) fn execute(op: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match op {
        OpV1::NextSpellUncounterable => {
            state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .popular_w05
                .next_uncounterable[ctx.controller.index()] = true;
        }
    }
}

/// A completed cast, including a cast without paying its mana cost. Copies
/// put directly on the stack never produce this event.
pub(crate) fn note_cast(state: &mut GameState, spell: ObjectId, controller: PlayerId) {
    if let Some(eternal) = state.eternal_v1.as_mut() {
        if std::mem::take(&mut eternal.popular_w05.next_uncounterable[controller.index()]) {
            crate::eternal_cards_v1::e3::mark_spell_uncounterable(state, spell);
        }
    }
}

pub(crate) fn cleanup(state: &mut GameState) {
    if let Some(eternal) = state.eternal_v1.as_mut() {
        eternal.popular_w05.next_uncounterable = [false; 2];
    }
}
