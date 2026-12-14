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

pub fn consult_the_star_charts() -> EffectOp {
    let look = |pick| {
        Box::new(EffectOp::LookTopPickToHandBottomRest {
            player: PlayerRef::Controller,
            count: crate::effect::LibraryLookCount::ControllerLandsV1,
            pick,
            choose_rest_order: false,
        })
    };
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: look(2),
        else_: look(1),
    }
}

pub(crate) fn land_count(state: &crate::state::GameState, player: crate::ids::PlayerId) -> u8 {
    let count = state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&id| crate::engine::object_has_type(state, id, crate::card_def::CardType::Land))
        .count();
    u8::try_from(count).unwrap_or(u8::MAX)
}

// A single mandatory tier uses the same pre-reduction surcharge as a Spree mode set.
pub(crate) fn mode_generic(name: &str, mode: u8) -> Option<u8> {
    match name {
        // Counter, copy, draw, counter+copy, counter+draw, copy+draw, all three.
        "Three Steps Ahead" => [1, 3, 2, 4, 3, 5, 6].get(usize::from(mode)).copied(),
        // As with the other additional-cost choices, the two modes have
        // the same effect. Mode 0 pays mana, mode 1 beholds a Jace.
        "Countersculpt" => [1, 0].get(usize::from(mode)).copied(),
        "Fire Magic" => [0, 2, 5].get(usize::from(mode)).copied(),
        _ => None,
    }
}
fn fire_damage(amount: i32) -> EffectOp {
    EffectOp::DamageAllCreatures {
        filter: crate::effect::CreatureFilter::All,
        amount,
    }
}
pub fn fire() -> EffectOp {
    fire_damage(1)
}
pub fn fira() -> EffectOp {
    fire_damage(2)
}
pub fn firaga() -> EffectOp {
    fire_damage(3)
}

use crate::card_def::{mana_color_mask, TargetSpec};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::state::{GameState, Target};
use crate::text_color_change_v1::{target_origin_color, TargetOriginV1};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TargetsV1 {
    RedOrGreenSpell,
    SpellManaValueAtLeastFour,
    SpellOrPermanentThenAny,
    PlayerThenAny,
    SpellThenCopy,
}

impl TargetsV1 {
    pub(crate) fn slots(self) -> &'static [TargetSpec] {
        match self {
            Self::SpellOrPermanentThenAny => &[
                TargetSpec::StandardV1(StandardTargetV1::SpellOrPermanentV1),
                TargetSpec::AnyTarget,
            ],
            Self::SpellThenCopy => &[TargetSpec::AnySpellOnStack, COPY_SPEC],
            Self::PlayerThenAny => &[TargetSpec::AnyPlayer, TargetSpec::AnyTarget],
            Self::RedOrGreenSpell | Self::SpellManaValueAtLeastFour => {
                &[TargetSpec::AnySpellOnStack]
            }
        }
    }
    pub(crate) fn stack_only(self) -> bool {
        self.slots() == [TargetSpec::AnySpellOnStack]
    }
    pub(crate) fn legal(
        self,
        controller: PlayerId,
        source: Option<(ObjectId, u32)>,
        origin: Option<TargetOriginV1>,
        index: usize,
        state: &GameState,
    ) -> Vec<Target> {
        let Some(&slot) = self.slots().get(index) else {
            return vec![];
        };
        let mut choices = crate::engine::legal_targets_for_controller(slot, &[], controller, state);
        choices.retain(|candidate| {
            if source.is_some_and(|(id, _)| *candidate == Target::Object(id)) {
                return false;
            }
            match self {
                Self::RedOrGreenSpell => {
                    let Target::Object(id) = *candidate else {
                        return false;
                    };
                    let mask = crate::engine::object_color_mask(state, id);
                    [ManaColor::R, ManaColor::G].into_iter().any(|color| {
                        let wanted = target_origin_color(state, origin, color);
                        mask & mana_color_mask(wanted) != 0
                    })
                }
                Self::SpellManaValueAtLeastFour => state.stack.iter().any(|item| {
                    item.kind == crate::state::StackItemKind::Spell
                        && Target::Object(item.source) == *candidate
                        && crate::engine::stack_spell_mana_value(state, item) >= 4
                }),
                Self::SpellOrPermanentThenAny | Self::PlayerThenAny | Self::SpellThenCopy => true,
            }
        });
        choices
    }
}

pub fn counter_spell() -> EffectOp {
    // Includes the standard 701.5 test for spells that cannot be countered.
    crate::eternal_cube_c1a_v1::stern_scolding()
}

use crate::effect::{
    EffectContinuation, EffectFrame, ExecCtx, LibraryCardFilter, LibrarySearchDestinationV1,
};
use crate::eternal_cards_v1::EternalOpV1;
use crate::event::{self, ProposedEvent};
use crate::standard_cards_v1::{StandardOpV1, StandardTargetV1};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    Revelation,
    Converge,
    Settle,
    InstantJace,
    Copy { index: u8 },
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(self, Self::Revelation | Self::Converge | Self::Settle)
    }
}

fn op(value: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW06V1(value)))
}

pub fn jeskai_revelation() -> EffectOp {
    op(OpV1::Revelation)
}
pub fn together_as_one() -> EffectOp {
    op(OpV1::Converge)
}
pub fn settle_the_wreckage() -> EffectOp {
    op(OpV1::Settle)
}

fn legal(ctx: &ExecCtx, state: &GameState, filter: TargetsV1, index: usize) -> bool {
    ctx.target_incarnation_matches(index, state)
        && crate::engine::effect_target_is_legal(
            state,
            ctx.source,
            ctx.controller,
            TargetSpec::StandardV1(StandardTargetV1::PopularW06V1(filter)),
            &ctx.targets,
            index,
        )
}

// Freeze both target legalities before the first instruction. A bounced
// permanent named again by the damage clause is no longer the same object.
fn revelation(ctx: &ExecCtx, state: &GameState) -> EffectOp {
    let filter = TargetsV1::SpellOrPermanentThenAny;
    let bounce = legal(ctx, state, filter, 0);
    let damage = legal(ctx, state, filter, 1);
    let mut ops = vec![];
    if bounce {
        ops.push(EffectOp::MoveObject {
            object: ObjectRef::Target(0),
            to_zone: Zone::Hand,
        });
    }
    if damage && (!bounce || ctx.targets[0] != ctx.targets[1]) {
        ops.push(EffectOp::DealDamage {
            target: TargetRef::Target(1),
            amount: 4,
        });
    }
    ops.extend([
        EffectOp::CreateTokensDynamic {
            token_def: crate::card_def::card_id_by_name("Monk Token").expect("Monk Token"),
            controller: PlayerRef::Controller,
            count: crate::card_def::DynamicValueDef::Fixed(2),
            tapped: false,
        },
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 2,
        },
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 4,
        },
    ]);
    EffectOp::Sequence(ops)
}

fn converge(ctx: &ExecCtx, state: &GameState) -> EffectOp {
    let filter = TargetsV1::PlayerThenAny;
    let colors = crate::eternal_lurrus_v1::colors_spent_on(state, ctx.source);
    let mut ops = vec![];
    if colors > 0 {
        if legal(ctx, state, filter, 0) {
            ops.push(EffectOp::DrawCards {
                player: PlayerRef::Target(0),
                count: u32::from(colors),
            });
        }
        if legal(ctx, state, filter, 1) {
            ops.push(EffectOp::DealDamage {
                target: TargetRef::Target(1),
                amount: i32::from(colors),
            });
        }
        ops.push(EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: i32::from(colors),
        });
    }
    EffectOp::Sequence(ops)
}

fn settle_attackers(ctx: &ExecCtx, state: &mut GameState) -> Result<EffectOp, String> {
    let [Target::Player(player)] = ctx.targets.as_slice() else {
        return Err("missing Settle player".into());
    };
    let attackers = state
        .engine
        .combat
        .attackers
        .iter()
        .copied()
        .filter(|&id| {
            let live = state.objects.get(id);
            live.zone == Zone::Battlefield
                && live.controller == *player
                && crate::engine::object_has_type(state, id, crate::card_def::CardType::Creature)
        })
        .collect::<Vec<_>>();
    if !attackers.is_empty() {
        event::propose_and_commit_batch(
            state,
            attackers
                .iter()
                .map(|&id| ProposedEvent::zone_change(id, Zone::Exile))
                .collect(),
        );
    }
    let exiled = attackers
        .into_iter()
        .filter(|&id| {
            state.objects.try_get(id).is_some_and(|live| {
                live.zone == Zone::Exile || (live.v4.is_token && live.zone != Zone::Battlefield)
            })
        })
        .count();
    let player = if *player == ctx.controller {
        PlayerRef::Controller
    } else {
        PlayerRef::Opponent
    };
    if exiled == 0 {
        return Ok(EffectOp::MayShuffleLibrary { player });
    }
    Ok(crate::eternal_cards_v1::may_search(
        player,
        EffectOp::SearchLibraryCardsToDestination {
            player,
            filter: LibraryCardFilter::BasicLand,
            max_targets: u16::try_from(exiled).map_err(|_| "too many attackers")?,
            destination: LibrarySearchDestinationV1::Battlefield { tapped: true },
        },
    ))
}

pub(crate) fn drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    op: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    let ctx = &continuation.ctx;
    let op = match op {
        OpV1::Revelation => revelation(ctx, state),
        OpV1::Converge => converge(ctx, state),
        OpV1::Settle => settle_attackers(ctx, state)?,
        OpV1::Copy { .. } | OpV1::InstantJace => return Err("unexpected synchronous frame".into()),
    };
    continuation.frames.push(EffectFrame::Program { op, path });
    Ok(false)
}

pub(crate) fn execute(op: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    if *op == OpV1::InstantJace {
        state
            .eternal_v1
            .get_or_insert_with(Default::default)
            .popular_w06
            .instant_jace[ctx.controller.index()] = true;
        return;
    }
    if let OpV1::Copy { index } = op {
        copy_target(ctx, state, usize::from(*index));
        return;
    }
    // Choice-bearing leaves must be run by the resumable interpreter.
    state.engine.halted = Some((
        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
        ctx.source,
    ));
}

const COPY_SPEC: TargetSpec =
    TargetSpec::StandardV1(StandardTargetV1::ControlledArtifactOrCreatureV1);

/// The counter mode also adds a colored pip, separate from the generic surcharge.
pub(crate) fn mode_blue(name: &str, mode: u8) -> bool {
    name == "Three Steps Ahead" && matches!(mode, 0 | 3 | 4 | 6)
}

pub fn copy_only() -> EffectOp {
    op(OpV1::Copy { index: 0 })
}

pub fn loot() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 2,
        },
        EffectOp::DiscardCards {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

pub fn counter_copy() -> EffectOp {
    EffectOp::Sequence(vec![counter_spell(), op(OpV1::Copy { index: 1 })])
}
pub fn counter_loot() -> EffectOp {
    EffectOp::Sequence(vec![counter_spell(), loot()])
}
pub fn copy_loot() -> EffectOp {
    EffectOp::Sequence(vec![copy_only(), loot()])
}
pub fn all_steps() -> EffectOp {
    EffectOp::Sequence(vec![counter_copy(), loot()])
}

fn copy_target(ctx: &ExecCtx, state: &mut GameState, index: usize) {
    let Some(&Target::Object(object)) = ctx.targets.get(index) else {
        return;
    };
    if !ctx.target_incarnation_matches(index, state)
        || !crate::engine::effect_target_is_legal(
            state,
            ctx.source,
            ctx.controller,
            COPY_SPEC,
            &ctx.targets[index..],
            0,
        )
    {
        return;
    }
    let Some(values) = crate::copy_entry_v1::capture_battlefield_copiable_values(state, object)
    else {
        return;
    };
    let producer = crate::state::AbilitySourceContractV4::capture(state, ctx.source);
    let donor = crate::state::ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    };
    // The C8b producer receipt is for ability instances. This is a spell.
    if let Err(crossed) = crate::eternal_cube_c8b_v1::create_token_copy(
        state,
        ctx.source,
        ctx.controller,
        producer,
        donor,
        values,
        None,
    ) {
        crossed.settle_at(state, ctx.source);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    instant_jace: [bool; 2],
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        !self.instant_jace.contains(&true)
    }
}

pub(crate) fn cleanup(state: &mut GameState) {
    if let Some(eternal) = state.eternal_v1.as_mut() {
        eternal.popular_w06 = StateV1::default();
    }
}

// This changes the player's timing permission. It includes newly created
// Jaces and never gives a planeswalker a second activation this turn.
pub(crate) fn instant_jace(state: &GameState, player: PlayerId, id: ObjectId) -> bool {
    state
        .eternal_v1
        .as_ref()
        .is_some_and(|e| e.popular_w06.instant_jace[player.index()])
        && state.objects.get(id).zone == Zone::Battlefield
        && state.objects.get(id).controller == player
        && crate::engine::object_has_type(state, id, crate::card_def::CardType::Planeswalker)
        && crate::engine::has_effective_subtype(state, id, crate::card_def::Subtype::Jace)
}

fn empower(amount: u8) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::E7bV1(
        crate::eternal_vintage_e7b_v1::E7bOpV1::EmpowerJaceV1 { amount },
    )))
}
pub fn jaces_machinations() -> EffectOp {
    EffectOp::Sequence(vec![op(OpV1::InstantJace), empower(8)])
}

use crate::effect::EffectObjectBinding;
use crate::engine::ChosenCreatureCostZoneV1 as CostZone;

pub fn countersculpt() -> EffectOp {
    EffectOp::Sequence(vec![counter_spell(), empower(1)])
}

pub(crate) fn beholds_jace(def: &crate::card_def::CardDef, mode: Option<u8>) -> bool {
    mode == Some(1) && def.name == "Countersculpt"
}

// Behold uses the existing two-zone cast choice and public reveal payment.
// Jace is a subtype, independent of the card name, legendary status or token status.
pub(crate) fn jaces(
    state: &GameState,
    player: PlayerId,
    zone: CostZone,
) -> Vec<EffectObjectBinding> {
    use crate::card_def::{Subtype, CARD_DEFS};
    let seat = &state.players[player.index()];
    let ids = match zone {
        CostZone::Hand => &seat.hand,
        CostZone::Battlefield => &seat.battlefield,
    };
    ids.iter()
        .copied()
        .filter_map(|object| {
            let live = state.objects.try_get(object)?;
            let legal = match zone {
                CostZone::Hand => {
                    live.zone == Zone::Hand
                        && live.owner == player
                        && CARD_DEFS
                            .get(usize::from(live.card_def))?
                            .subtypes
                            .contains(&Subtype::Jace)
                }
                CostZone::Battlefield => {
                    live.zone == Zone::Battlefield
                        && live.controller == player
                        && crate::engine::has_effective_subtype(state, object, Subtype::Jace)
                }
            };
            legal.then_some(EffectObjectBinding {
                object,
                expected_zone: live.zone,
                expected_zone_change_count: live.zone_change_count,
            })
        })
        .collect()
}

pub(crate) fn can_behold(state: &GameState, player: PlayerId) -> bool {
    [CostZone::Battlefield, CostZone::Hand]
        .into_iter()
        .any(|zone| !jaces(state, player, zone).is_empty())
}
