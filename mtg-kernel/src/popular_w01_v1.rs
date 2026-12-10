//! December 2026 coverage, lane 1.
use crate::card_def::{card_id_by_name, CardDef, CardType, Supertype, TargetSpec};
use crate::effect::{
    CreatureFilter, EffectCond, EffectOp, ExecCtx, LibraryCardFilter, ObjectRef, PlayerRef,
};
use crate::eternal_cards_v1::{EternalOpV1, EternalTriggerV1};
use crate::eternal_legacy_e9a_v1::TurnV1;
use crate::event::{self, CommittedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::popular_counters_v1::{self as counters, CounterV1};
use crate::standard_cards_v1::{StandardOpV1, StandardTriggerV1};
use crate::state::{CastMethodV4, GameState, Target, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

const KIRK: &str = "Captain James T. Kirk";

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    ArmWarriors,
    AddQuest,
    DiscardBelowThreeQuests,
    ProhibitNoncreatureSpells,
    MoltenRain,
}

fn op(leaf: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW01V1(leaf)))
}

pub fn encampment() -> EffectOp {
    op(OpV1::ArmWarriors)
}

pub(crate) fn execute(leaf: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match leaf {
        OpV1::MoltenRain => resolve_molten_rain(ctx, state),
        OpV1::ProhibitNoncreatureSpells => {
            let turn = TurnV1::now(state);
            let lane = &mut state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .popular_w01;
            lane.restricted[ctx.controller.opponent().index()] = Some(turn);
        }
        OpV1::ArmWarriors => crate::popular_w10_v1::arm_attack_tokens(
            ctx,
            state,
            crate::popular_w10_v1::AttackTokensV1::TwoRedWarriors,
        ),
        OpV1::AddQuest => {
            if let Some(id) = crate::eternal_premodern_p1a_v1::live_ability_source(ctx, state) {
                if counters::add_counter(state, id, ctx.controller, CounterV1::Quest, 1).is_err() {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ctx.source,
                    ));
                }
            }
        }
        OpV1::DiscardBelowThreeQuests => {
            let Some(source) = ctx.ability_source_contract else {
                return;
            };
            let host = crate::state::ObjectLinkV4 {
                object: source.source,
                zone_change_count: source.zone_change_count,
            };
            if counters::counter_count_at(state, host, CounterV1::Quest) < 3 {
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
        "Ranger-Captain of Eos" => &RANGER_TRIGGERS,
        "Haliya, Guided by Light" => &HALIYA_TRIGGERS,
        _ => &[],
    }
}

const RANGER_TRIGGERS: [TriggeredAbilityDef; 1] = [triggered(TriggerCondition::Etb, ranger_search)];

fn ranger_search() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            EffectOp::Sequence(Vec::new()),
            EffectOp::SearchLibraryToHand {
                player: PlayerRef::Controller,
                filter: LibraryCardFilter::CreatureManaValueAtMost(1),
            },
        ],
    }
}

pub fn ranger_silence() -> EffectOp {
    op(OpV1::ProhibitNoncreatureSpells)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    restricted: [Option<TurnV1>; 2],
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.restricted == [None; 2]
    }
}

pub(crate) fn begin_turn(state: &mut GameState, _player: PlayerId) {
    let turn = TurnV1::now(state);
    if let Some(eternal) = state.eternal_v1.as_mut() {
        for slot in &mut eternal.popular_w01.restricted {
            if *slot != Some(turn) {
                *slot = None;
            }
        }
    }
}

/// Check the form being cast, including the spell half of an Adventure.
pub(crate) fn cast_prohibited(
    state: &GameState,
    player: PlayerId,
    def: &CardDef,
    method: CastMethodV4,
) -> bool {
    state.eternal_v1.as_ref().is_some_and(|eternal| {
        eternal.popular_w01.restricted[player.index()] == Some(TurnV1::now(state))
    }) && !crate::source_type_hexproof_v1::spell_types(def, method)
        .is_ok_and(|types| types.contains(CardType::Creature))
}

const MISSION: &str = "Anthropological Mission";
const MISSION_TRIGGERS: [TriggeredAbilityDef; 1] =
    [triggered(TriggerCondition::CastNoncreatureSpell, mission)];

// Read the original permanent's quest count after the draw, including
// when a replacement changes the draw or the source has already left.
fn mission() -> EffectOp {
    EffectOp::Sequence(vec![
        op(OpV1::AddQuest),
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
    (triggers_for(name).iter().any(|trigger| {
        crate::trigger::source_bound_trigger_program_matches(&(trigger.effect)(), effect)
    }) || delayed_effect_matches(name, effect))
    .then_some(TargetSpec::None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerV1 {
    AnotherCreatureOrArtifactEnters,
}

const HALIYA_TRIGGERS: [TriggeredAbilityDef; 4] = [
    triggered(TriggerCondition::Etb, gain_one),
    triggered(
        TriggerCondition::StandardV1(StandardTriggerV1::EternalV1(
            EternalTriggerV1::PopularW01V1(TriggerV1::AnotherCreatureOrArtifactEnters),
        )),
        gain_one,
    ),
    triggered(TriggerCondition::BeginningControllerEndStep, haliya_draw),
    triggered(TriggerCondition::BeginningEndStepAfterWarp, warp_exile),
];

fn gain_one() -> EffectOp {
    EffectOp::GainLife {
        player: PlayerRef::Controller,
        amount: 1,
    }
}

fn warp_exile() -> EffectOp {
    EffectOp::BindWarpExileToTriggerSource
}

fn haliya_draw() -> EffectOp {
    // "Draw a card if ..." is checked only on resolution.
    EffectOp::Conditional {
        cond: EffectCond::ControllerGainedLifeAtLeastV1(3),
        then: Box::new(EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        }),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

pub(crate) fn trigger_matches(
    condition: TriggerV1,
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    match condition {
        TriggerV1::AnotherCreatureOrArtifactEnters => {
            crate::trigger::battlefield_entry_object(&events[index]).is_some_and(|object| {
                object != source
                    && state.objects.get(object).controller == state.objects.get(source).controller
                    && (crate::engine::object_has_type(state, object, CardType::Creature)
                        || crate::engine::object_has_type(state, object, CardType::Artifact))
            })
        }
    }
}

pub fn molten_rain() -> EffectOp {
    op(OpV1::MoltenRain)
}

fn resolve_molten_rain(ctx: &ExecCtx, state: &mut GameState) {
    let Some(&Target::Object(land)) = ctx.targets.first() else {
        return;
    };
    if !ctx.target_incarnation_matches(0, state)
        || !crate::engine::effect_target_is_legal(
            state,
            ctx.source,
            ctx.controller,
            TargetSpec::Land,
            &ctx.targets,
            0,
        )
    {
        return;
    }
    // Capture before destruction. An indestructible or regenerated nonbasic
    // land still causes damage, and the recipient need not own the land.
    let controller = state.objects.get(land).controller;
    let nonbasic = !crate::engine::effective_supertypes(state, land).contains(&Supertype::Basic);
    crate::effect::execute(
        &EffectOp::DestroyObject {
            object: ObjectRef::Target(0),
        },
        ctx,
        state,
    );
    if nonbasic {
        event::propose_and_commit(
            state,
            event::damage_from_exec_ctx_v1(ctx, Target::Player(controller), 2),
        );
    }
}

pub(crate) fn escapes_with_counter(name: Option<&str>) -> bool {
    name == Some("Underworld Rage-Hound")
}

// Option 0 allows discarding or declining. Option 1 pays with an artifact.
// Keep these paths stable through payment, even when the last artifact leaves
// or the last hand card is discarded before the draw replacement is offered.
fn vision_options() -> Vec<EffectOp> {
    let player = PlayerRef::Controller;
    vec![
        crate::eternal_vintage_e7b_v1::may_discard_then_draw(2),
        EffectOp::Sequence(vec![
            EffectOp::SacrificeCreature {
                player,
                filter: crate::effect::CreatureSacrificeFilter::PermanentType(CardType::Artifact),
            },
            EffectOp::DrawCards { player, count: 2 },
        ]),
    ]
}

pub fn vision_of_love() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vision_options(),
    }
}

pub(crate) fn skip_unpayable_sacrifice(
    options: &[EffectOp],
    ctx: &ExecCtx,
    state: &GameState,
) -> bool {
    matches!(
        options,
        [
            EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::E7bV1(
                crate::eternal_vintage_e7b_v1::E7bOpV1::MayDiscardThenDrawV1 { draws: 2 }
            ))),
            EffectOp::Sequence(_)
        ]
    ) && options == vision_options()
        && !state.players[ctx.controller.index()]
            .battlefield
            .iter()
            .copied()
            .any(|object| {
                state.objects.get(object).controller == ctx.controller
                    && crate::engine::object_has_type(state, object, CardType::Artifact)
            })
}
