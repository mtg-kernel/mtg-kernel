//! December field spells and lands, lane 02.
use crate::card_def::{CardType, DynamicValueDef, Keywords, Supertype, TargetSpec, CARD_DEFS};
use crate::effect::{EffectOp, ExecCtx, ObjectRef, TargetRef};
use crate::eternal_cards_v1::EternalOpV1;
use crate::eternal_premodern_p1a_v1::legal_object_target;
use crate::event::{self, ProposedEvent};
use crate::ids::ObjectId;
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, Target};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    // Scoped to the zone-change event. A replacement that redirects the
    // card elsewhere must never mark its next trip to the battlefield.
    #[serde(skip)]
    returning: Option<ObjectId>,
}
impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.returning.is_none()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    DestroySmallNonlands,
    DeliriumDoubleStrike,
    ReturnNonlegendaryWithCounter,
}
impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        false
    }
}
fn program(op: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW02V1(op)))
}
pub(crate) fn filter_targets(
    state: &GameState,
    source: u16,
    spec: TargetSpec,
    legal: &mut Vec<Target>,
) {
    if CARD_DEFS[source as usize].name == "Persist"
        && spec == TargetSpec::CreatureCardInOwnGraveyard
    {
        legal.retain(|target| {
            let Target::Object(id) = *target else {
                return false;
            };
            !CARD_DEFS[state.objects.get(id).card_def as usize]
                .supertypes
                .contains(&Supertype::Legendary)
        });
    }
}
pub(crate) fn apply_entry_counters(
    state: &mut GameState,
    object: ObjectId,
    input: Option<&crate::doubling_season_v48::ReplacementInputV48>,
) {
    if state
        .eternal_v1
        .as_ref()
        .and_then(|e| e.popular_w02.returning)
        != Some(object)
        || input.map_or_else(
            || {
                crate::eternal_sideboard_s1n_v1::controls_darksteel_angel(
                    state,
                    state.objects.get(object).controller,
                )
            },
            |captured| captured.entry_prevents_minus1_minus1_v1,
        )
    {
        return;
    }
    let live = state.objects.get(object);
    let Some(total) = crate::doubling_season_v48::entry_amount(state, input, live.controller, 1)
        .ok()
        .and_then(|n| i16::try_from(n).ok())
        .and_then(|n| live.counters.minus1_minus1.checked_add(n))
    else {
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            object,
        ));
        return;
    };
    state.objects.get_mut(object).counters.minus1_minus1 = total;
}
pub(crate) fn execute(op: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match op {
        OpV1::DestroySmallNonlands => {
            let small = state
                .players
                .iter()
                .flat_map(|p| p.battlefield.iter().copied())
                .filter(|&id| {
                    !crate::engine::object_has_type(state, id, CardType::Land)
                        && crate::engine::object_mana_value(state, id) <= 1
                })
                .collect();
            crate::eternal_premodern_p1a_v1::destroy_batch(state, small);
        }
        OpV1::DeliriumDoubleStrike => {
            if crate::eternal_cards_v1::controller_has_delirium(ctx.controller, state) {
                crate::effect::execute(
                    &EffectOp::GrantKeywordTargetUntilEndOfTurn {
                        object: ObjectRef::Target(0),
                        keyword: Keywords::DOUBLE_STRIKE,
                    },
                    ctx,
                    state,
                );
            }
        }
        OpV1::ReturnNonlegendaryWithCounter => {
            let Some(card) =
                legal_object_target(ctx, state, 0, TargetSpec::CreatureCardInOwnGraveyard)
            else {
                return;
            };
            let previous = state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .popular_w02
                .returning
                .replace(card);
            event::propose_and_commit(
                state,
                ProposedEvent::zone_change_to_battlefield_under_controller(card, ctx.controller),
            );
            state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .popular_w02
                .returning = previous;
        }
    }
}

pub fn persist() -> EffectOp {
    program(OpV1::ReturnNonlegendaryWithCounter)
}

pub fn delirium_double_strike() -> EffectOp {
    program(OpV1::DeliriumDoubleStrike)
}

pub fn violent_urge() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::PumpTargetUntilEndOfTurnDynamic {
            target: TargetRef::Target(0),
            power: DynamicValueDef::Fixed(1),
            toughness: DynamicValueDef::Fixed(0),
        },
        EffectOp::GrantKeywordTargetUntilEndOfTurn {
            object: ObjectRef::Target(0),
            keyword: Keywords::FIRST_STRIKE,
        },
        delirium_double_strike(),
    ])
}

pub fn pest_control() -> EffectOp {
    program(OpV1::DestroySmallNonlands)
}
