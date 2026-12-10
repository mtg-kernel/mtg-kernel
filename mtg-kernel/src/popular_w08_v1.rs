//! Native programs for the December 2026 extension, W08.

use crate::card_def::{card_id_by_name, CardType, Keywords, Subtype};
use crate::copy_entry_v1::CreatureCopyRuleV1;

/// The limit includes colored mana and cost increases, and is zero on a
/// noncast entry. Both exceptions become part of the copiable values.
pub(crate) fn copy_entry_rule(name: &str) -> Option<CreatureCopyRuleV1> {
    match name {
        "Mockingbird" => Some(CreatureCopyRuleV1::ManaSpent {
            added_subtype: Subtype::Bird,
            added_keyword: Keywords::FLYING,
        }),
        _ => None,
    }
}

use crate::card_def::{TargetSpec, CARD_DEFS};
use crate::effect::{
    EffectContinuation, EffectFrame, EffectObjectBinding, EffectOp, ExecCtx, PlayerRef,
};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::{EternalOpV1, EternalTriggerV1};
use crate::eternal_cube_c6c_v1::EmblemV1;
use crate::eternal_legacy_e9a_v1::{active_named, battlefield, live_link, TurnV1};
use crate::eternal_premodern_p1a_v1::live_ability_source;
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId, StackItemId};
use crate::standard_cards_v1::{StandardOpV1, StandardTriggerV1};
use crate::state::{AbilitySourceContractV4, StackTargetContractV4};
use crate::state::{GameState, LinkedExileRecordV4, ObjectLinkV4, Target, Zone};
use crate::step_bound_v1::ChargeV1;
use crate::trigger::{PendingTrigger, TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    SaltVampire,
    StarcageExile,
    StarcageRecycle,
    DellianEmblem,
    CreateRats,
    PowerUp,
    Renew,
    WaterbendWard {
        ward_target: StackTargetContractV4,
        item: StackItemId,
    },
    DeclineWard {
        item: StackItemId,
    },
    PayWard,
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(
            self,
            Self::SaltVampire | Self::WaterbendWard { .. } | Self::PayWard
        )
    }
}

fn op(leaf: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW08V1(leaf)))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChoiceV1 {
    ExileNonland,
    Waterbend { remaining: u8 },
}

impl ChoiceV1 {
    pub(crate) fn chooser_private(&self) -> bool {
        matches!(self, Self::ExileNonland)
    }

    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        match self {
            Self::ExileNonland => crate::rl::TargetSelectionPurposeV4::CardSelection,
            Self::Waterbend { .. } => crate::rl::TargetSelectionPurposeV4::CostPayment,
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

const SALT: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, || op(OpV1::SaltVampire))];
const VREN: &str = "Vren, the Relentless";
const UNAGI: &str = "The Unagi of Kyoshi Island";
const UNAGI_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(condition(TriggerV1::OpponentSecondDraw), || {
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 2,
        }
    })];
const RAT: &str = "Vren Rat Token";
const VREN_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(condition(TriggerV1::EachEndStep), || {
        op(OpV1::CreateRats)
    })];
const STARCAGE: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, || op(OpV1::StarcageExile))];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        "Salt Vampire" => &SALT,
        "Pinnacle Starcage" => &STARCAGE,
        VREN => &VREN_TRIGGERS,
        UNAGI => &UNAGI_TRIGGERS,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    if delayed_effect_matches(name, effect) {
        return Some(if name == UNAGI {
            TargetSpec::None
        } else {
            TargetSpec::TargetOpponent
        });
    }
    triggers_for(name)
        .iter()
        .any(|trigger| (trigger.effect)() == *effect)
        .then_some(match name {
            "Salt Vampire" => TargetSpec::TargetOpponent,
            _ => TargetSpec::None,
        })
}

fn legal_target(ctx: &ExecCtx, state: &GameState, spec: TargetSpec) -> bool {
    ctx.target_incarnation_matches(0, state)
        && ctx.ability_source_contract.is_some_and(|source| {
            crate::engine::effect_target_is_legal_from_ability_source(
                state,
                source,
                ctx.controller,
                spec,
                &ctx.targets,
                0,
            )
        })
}

fn nonland_in_hand(state: &GameState, object: ObjectId) -> bool {
    let live = state.objects.get(object);
    live.zone == Zone::Hand && !CARD_DEFS[usize::from(live.card_def)].is_land
}

pub(crate) fn drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    leaf: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    match leaf {
        OpV1::WaterbendWard { ward_target, item } => {
            let controller = continuation.ctx.controller;
            let payer = controller.opponent();
            if crate::effect::validate_ward_targeter_provenance(
                state,
                *ward_target,
                controller,
                *item,
                payer,
                true,
            )?
            .is_none()
            {
                return Ok(false);
            }
            if !can_waterbend(state, payer, 4) {
                counter(state, *item)?;
            } else {
                continuation.frames.push(EffectFrame::Program {
                    op: EffectOp::Choice {
                        controller: PlayerRef::Opponent,
                        options: vec![op(OpV1::DeclineWard { item: *item }), op(OpV1::PayWard)],
                    },
                    path,
                });
            }
            Ok(false)
        }
        OpV1::PayWard => waterbend(state, continuation, 4, path),
        OpV1::DeclineWard { item } => {
            counter(state, *item)?;
            Ok(false)
        }
        OpV1::SaltVampire => {
            let ctx = &continuation.ctx;
            let Some(&Target::Player(opponent)) = ctx.targets.first() else {
                return Ok(false);
            };
            if !legal_target(ctx, state, TargetSpec::TargetOpponent) {
                return Ok(false);
            }
            let player = ctx.controller;
            let hand = state.players[opponent.index()].hand.clone();
            let mut bindings = Vec::new();
            for card in hand {
                // spellbench-reviewed-look: Salt Vampire's controller looks at the entire hand.
                state.reveal_distinct_hand_card(player, opponent, card)?;
                if nonland_in_hand(state, card) {
                    bindings.push(EffectObjectBinding {
                        object: card,
                        expected_zone: Zone::Hand,
                        expected_zone_change_count: state.objects.get(card).zone_change_count,
                    });
                }
            }
            if bindings.is_empty() {
                return Ok(false);
            }
            let choice = E3ChoiceV1 {
                kind: E3ChoiceKindV1::PopularW08V1(ChoiceV1::ExileNonland),
                player,
                candidates: bindings.iter().map(|b| Target::Object(b.object)).collect(),
                bindings,
                min: 0,
                max: 1,
                ordered: false,
                path,
                remaining: continuation.frames.clone(),
            };
            e3::offer(continuation, choice);
            Ok(true)
        }
        other => {
            execute(other, &continuation.ctx, state);
            Ok(false)
        }
    }
}

pub(crate) fn finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    kind: &ChoiceV1,
    bindings: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    match kind {
        ChoiceV1::Waterbend { remaining } => {
            let player = continuation.ctx.controller.opponent();
            let Some(binding) = bindings.first() else {
                pay_mana(state, player, *remaining)?;
                return Ok(false);
            };
            if *remaining == 0
                || bindings.len() != 1
                || !tappable(state, player).contains(&binding.object)
            {
                return Err("invalid waterbend tap".into());
            }
            event::try_propose_and_commit(state, ProposedEvent::tap(binding.object))
                .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
            waterbend(state, continuation, *remaining - 1, choice.path.clone())
        }
        ChoiceV1::ExileNonland => {
            let Some(chosen) = bindings.first() else {
                return Ok(false);
            };
            let card = chosen.object;
            let Some(&Target::Player(opponent)) = continuation.ctx.targets.first() else {
                return Err("Salt Vampire lost its opponent".into());
            };
            if bindings.len() != 1
                || !state.players[opponent.index()].hand.contains(&card)
                || !nonland_in_hand(state, card)
                || state.objects.get(card).zone_change_count != chosen.expected_zone_change_count
            {
                return Err(
                    "Salt Vampire choice is no longer a nonland in the target's hand".into(),
                );
            }
            event::try_propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Exile))
                .map_err(|crossed| {
                    crossed.settle_at(state, continuation.ctx.source);
                    crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1.to_owned()
                })?;
            continuation.frames.push(EffectFrame::Program {
                op: EffectOp::DrawCards {
                    player: PlayerRef::Target(0),
                    count: 1,
                },
                path: choice.path.clone(),
            });
            Ok(false)
        }
    }
}

pub(crate) fn execute(leaf: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    let result = match leaf {
        OpV1::StarcageExile => starcage_exile(ctx, state),
        OpV1::StarcageRecycle => recycle(ctx, state),
        OpV1::PowerUp | OpV1::Renew => {
            let power = matches!(leaf, OpV1::PowerUp);
            let target = if power {
                live_ability_source(ctx, state)
            } else if let Some(&Target::Object(object)) = ctx.targets.first() {
                legal_target(ctx, state, TargetSpec::Creature).then_some(object)
            } else {
                None
            };
            if let Some(target) = target {
                place_keyword_counters(state, ctx, target, power);
            }
            Ok(())
        }
        OpV1::CreateRats => {
            let count = read_state(state)
                .and_then(|s| s.creatures_exiled)
                .filter(|(turn, _)| *turn == TurnV1::now(state))
                .map_or(0, |(_, n)| n[ctx.controller.opponent().index()]);
            create_tokens(state, ctx, RAT, count as usize)
        }
        OpV1::DellianEmblem => {
            if let Some(source) = ctx.ability_source_contract {
                write_state(state).emblems.push(EmblemV1 {
                    source,
                    controller: ctx.controller,
                });
            }
            Ok(())
        }
        OpV1::DeclineWard { item } => {
            if counter(state, *item).is_err() && crate::step_bound_v1::crossed_v1(state).is_ok() {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ctx.source,
                ));
            }
            Ok(())
        }
        OpV1::SaltVampire | OpV1::WaterbendWard { .. } | OpV1::PayWard => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
            return;
        }
    };
    if let Err(crossed) = result {
        crossed.settle_at(state, ctx.source);
    }
}

pub fn starcage_recycle() -> EffectOp {
    op(OpV1::StarcageRecycle)
}

fn starcage_exile(ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    let Some(source) = ctx.ability_source_contract else {
        return Ok(());
    };
    if live_ability_source(ctx, state).is_none() {
        return Ok(());
    }
    // Freeze the set before any permanent leaves. Artifact lands qualify.
    let victims = state
        .objects
        .iter()
        .filter_map(|(object, live)| {
            (live.zone == Zone::Battlefield
                && crate::engine::object_mana_value(state, object) <= 2
                && [CardType::Artifact, CardType::Creature]
                    .iter()
                    .any(|&ty| crate::engine::object_has_type(state, object, ty)))
            .then_some((object, live.zone_change_count, live.v4.is_token))
        })
        .collect::<Vec<_>>();
    event::try_propose_and_commit_batch(
        state,
        victims
            .iter()
            .map(|&(object, ..)| ProposedEvent::zone_change(object, Zone::Exile))
            .collect(),
    )?;
    if state.engine.halted.is_some() || crate::graveyard_order_v1::paused(state) {
        return Ok(());
    }
    let link = ObjectLinkV4 {
        object: source.source,
        zone_change_count: source.zone_change_count,
    };
    for (object, generation, token) in victims {
        let after = state.objects.get(object);
        if token
            || after.zone != Zone::Exile
            || generation.checked_add(1) != Some(after.zone_change_count)
        {
            continue;
        }
        state.engine.linked_exile_records.push(LinkedExileRecordV4 {
            source,
            exiled: object,
            exiled_card_def: after.card_def,
            exiled_owner: after.owner,
            exiled_zone_change_count: after.zone_change_count,
        });
        state.objects.get_mut(object).v4.exiled_by = Some(link);
    }
    Ok(())
}

pub(crate) fn starcage_definition(card_def: u16) -> bool {
    CARD_DEFS[usize::from(card_def)].name == "Pinnacle Starcage"
}

fn linked_cards(state: &GameState, source: ObjectId, generation: u32) -> Vec<ObjectLinkV4> {
    state
        .engine
        .linked_exile_records
        .iter()
        .filter_map(|row| {
            let live = state.objects.try_get(row.exiled)?;
            (row.source.source == source
                && row.source.zone_change_count == generation
                && starcage_definition(row.source.card_def)
                && live.zone == Zone::Exile
                && live.zone_change_count == row.exiled_zone_change_count)
                .then_some(ObjectLinkV4 {
                    object: row.exiled,
                    zone_change_count: row.exiled_zone_change_count,
                })
        })
        .collect()
}

/// CR 610.3. Return the surviving linked cards simultaneously under their owners.
pub(crate) fn return_starcage(
    state: &mut GameState,
    source: ObjectId,
    generation: u32,
) -> ChargeV1 {
    let cards = linked_cards(state, source, generation);
    if cards.is_empty() {
        return Ok(());
    }
    state.engine.linked_exile_records.retain(|row| {
        row.source.source != source
            || row.source.zone_change_count != generation
            || !starcage_definition(row.source.card_def)
    });
    let events = cards
        .into_iter()
        .map(|link| {
            ProposedEvent::zone_change_to_battlefield_under_controller(
                link.object,
                state.objects.get(link.object).owner,
            )
        })
        .collect();
    event::try_propose_and_commit_batch(state, events)
}

fn create_tokens(state: &mut GameState, ctx: &ExecCtx, name: &str, count: usize) -> ChargeV1 {
    if count == 0 {
        return Ok(());
    }
    let token_def = card_id_by_name(name).expect("registered token");
    event::try_propose_and_commit_batch(
        state,
        (0..count)
            .map(|_| ProposedEvent::create_token(token_def, ctx.controller))
            .collect(),
    )
}

fn recycle(ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    let Some(source) = ctx.ability_source_contract else {
        return Ok(());
    };
    let cards = linked_cards(state, source.source, source.zone_change_count);
    if !cards.is_empty() {
        event::try_propose_and_commit_batch(
            state,
            cards
                .iter()
                .map(|link| ProposedEvent::zone_change(link.object, Zone::Graveyard))
                .collect(),
        )?;
        if state.engine.halted.is_some() || crate::graveyard_order_v1::paused(state) {
            return Ok(());
        }
        let count = cards
            .iter()
            .filter(|link| {
                let after = state.objects.get(link.object);
                after.zone == Zone::Graveyard
                    && link.zone_change_count.checked_add(1) == Some(after.zone_change_count)
            })
            .count();
        create_tokens(state, ctx, "Robot Token", count)?;
    }
    crate::effect::try_execute_v1(
        &EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::SacrificeSourceV1)),
        ctx,
        state,
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    emblems: Vec<EmblemV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    creatures_exiled: Option<(TurnV1, [u32; 2])>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keyword_counters: Vec<CounterRow>,
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.emblems.is_empty()
            && self.creatures_exiled.is_none()
            && self.keyword_counters.is_empty()
    }
}

fn read_state(state: &GameState) -> Option<&StateV1> {
    state
        .eternal_v1
        .as_ref()
        .map(|eternal| &eternal.popular_w08)
}

fn write_state(state: &mut GameState) -> &mut StateV1 {
    &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w08
}

pub fn dellian_gain() -> EffectOp {
    EffectOp::GainLife {
        player: PlayerRef::Controller,
        amount: 3,
    }
}

pub fn dellian_draw() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        EffectOp::LoseLife {
            player: PlayerRef::Controller,
            amount: 1,
        },
    ])
}

pub fn dellian_destroy() -> EffectOp {
    EffectOp::DestroyObject {
        object: crate::effect::ObjectRef::Target(0),
    }
}

pub fn dellian_emblem() -> EffectOp {
    op(OpV1::DellianEmblem)
}

pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    if name == UNAGI {
        return matches!(
            effect,
            EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW08V1(
                OpV1::WaterbendWard { .. }
            )))
        );
    }
    name == "Professor Dellian Fel"
        && matches!(effect, EffectOp::LoseLife {
        player: PlayerRef::Target(0), amount
    } if *amount > 0)
}

/// Each emblem sees each distinct gain, including after the maker has left.
pub(crate) fn delayed_triggers(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    let mut triggers = waterbend_triggers(state, events);
    let Some(records) = read_state(state) else {
        return triggers;
    };
    for event in events {
        let CommittedEvent::LifeGain { player, amount } = *event else {
            continue;
        };
        if amount <= 0 {
            continue;
        }
        for emblem in records.emblems.iter().filter(|e| e.controller == player) {
            let mut trigger = crate::eternal_cards_v1::delayed_trigger(
                emblem.source,
                player,
                EffectOp::LoseLife {
                    player: PlayerRef::Target(0),
                    amount,
                },
            );
            trigger.target_spec = TargetSpec::TargetOpponent;
            triggers.push(trigger);
        }
    }
    triggers
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerV1 {
    EachEndStep,
    OpponentSecondDraw,
}

const fn condition(kind: TriggerV1) -> TriggerCondition {
    TriggerCondition::StandardV1(StandardTriggerV1::EternalV1(
        EternalTriggerV1::PopularW08V1(kind),
    ))
}

pub(crate) fn trigger_matches(
    condition: TriggerV1,
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    match condition {
        TriggerV1::EachEndStep => matches!(events[index], CommittedEvent::BeginningEndStep { .. }),
        TriggerV1::OpponentSecondDraw => {
            let opponent = state.objects.get(source).controller.opponent();
            let drawn = |event: &CommittedEvent| {
                matches!(event, CommittedEvent::Draw {
                player, object: Some(_)
            } if *player == opponent)
            };
            drawn(&events[index])
                && state.players[opponent.index()].draws_this_turn as usize
                    == 2 + events[index + 1..].iter().filter(|e| drawn(e)).count()
        }
    }
}

/// Called both for the simultaneous pre-move snapshot and for individual deaths.
pub(crate) fn vren_replaces_death(state: &GameState, object: ObjectId) -> bool {
    let live = state.objects.get(object);
    live.zone == Zone::Battlefield
        && crate::engine::object_has_type(state, object, CardType::Creature)
        && battlefield(state).any(|id| {
            state.objects.get(id).controller != live.controller && active_named(state, id, VREN)
        })
}

/// Counts actual exiles, including tokens, even if Vren enters later in the turn.
/// The controller is captured before the zone change resets it to the owner.
pub(crate) fn note_exile(state: &mut GameState, controller: PlayerId) {
    let turn = TurnV1::now(state);
    let record = &mut write_state(state).creatures_exiled;
    let mut totals = record
        .filter(|(key, _)| *key == turn)
        .map_or([0; 2], |(_, n)| n);
    totals[controller.index()] += 1;
    *record = Some((turn, totals));
}

pub(crate) fn rat_bonus(state: &GameState, object: ObjectId) -> i128 {
    if !active_named(state, object, RAT) {
        return 0;
    }
    let controller = state.objects.get(object).controller;
    battlefield(state)
        .filter(|&id| {
            id != object
                && state.objects.get(id).controller == controller
                && crate::engine::has_effective_subtype(state, id, Subtype::Rat)
        })
        .count() as i128
}

pub fn renew() -> EffectOp {
    op(OpV1::Renew)
}

pub fn power_up() -> EffectOp {
    op(OpV1::PowerUp)
}

pub(crate) const CAPTAIN: &str = "Captain Marvel, Earth's Protector";

/// The restriction follows the paid activation even if the ability is countered.
pub(crate) fn power_up_allowed(state: &GameState, id: ObjectId, index: usize) -> bool {
    let live = state.objects.get(id);
    index != 0
        || CARD_DEFS[usize::from(live.card_def)].name != CAPTAIN
        || !live
            .v4
            .creature_upgrade
            .as_ref()
            .is_some_and(|u| u.once_activated.contains(&0))
}

pub(crate) fn power_up_paid(state: &mut GameState, id: ObjectId, index: usize) {
    let live = state.objects.get_mut(id);
    if index == 0 && CARD_DEFS[usize::from(live.card_def)].name == CAPTAIN {
        live.v4
            .creature_upgrade
            .get_or_insert_with(Default::default)
            .once_activated
            .push(0);
    }
}

/// The cost reduction follows taxes, before effects with a one-mana floor.
/// A borrowed power-up uses the host's cost, including its actual white pips.
pub(crate) fn power_up_cost(
    state: &GameState,
    id: ObjectId,
    components: &[crate::card_def::CostComponent],
    mut cost: crate::mana::Cost,
) -> crate::mana::Cost {
    use crate::mana::{ManaColor, Pip};
    let host = state.objects.get(id);
    if !host.v4.entered_battlefield_this_turn || host.zone != Zone::Battlefield {
        return cost;
    }
    let Some(captain) = card_id_by_name(CAPTAIN) else {
        return cost;
    };
    if !std::ptr::eq(
        CARD_DEFS[usize::from(captain)].activated_abilities[0].cost,
        components,
    ) {
        return cost;
    }
    let printed = CARD_DEFS[usize::from(host.card_def)].cost;
    let white = printed
        .pips
        .iter()
        .filter(|pip| {
            matches!(
                pip,
                Pip::Colored(ManaColor::W)
                    | Pip::Hybrid(ManaColor::W, _)
                    | Pip::Hybrid(_, ManaColor::W)
                    | Pip::Phyrexian(ManaColor::W)
            )
        })
        .count()
        .min(cost.pips.len());
    cost.pips = &cost.pips[white..];
    // CR 118.7b-c. Unmatched or excess colored reductions apply to generic mana.
    let extra = u8::try_from(printed.pips.len() - white).unwrap_or(u8::MAX);
    cost.generic = cost
        .generic
        .saturating_sub(printed.generic.saturating_add(extra));
    cost
}

/// Three additional kinds alongside the engine's existing lifelink counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CounterV1 {
    Flying,
    Deathtouch,
    Indestructible,
}

impl CounterV1 {
    pub const ALL: [Self; 3] = [Self::Flying, Self::Deathtouch, Self::Indestructible];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Flying => "flying",
            Self::Deathtouch => "deathtouch",
            Self::Indestructible => "indestructible",
        }
    }

    fn keyword(self) -> Keywords {
        match self {
            Self::Flying => Keywords::FLYING,
            Self::Deathtouch => Keywords::DEATHTOUCH,
            Self::Indestructible => Keywords::INDESTRUCTIBLE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct CounterRow {
    host: ObjectLinkV4,
    kind: CounterV1,
    amount: i32,
    timestamp: u64,
}

fn counter_rows(state: &GameState, host: ObjectLinkV4) -> impl Iterator<Item = &CounterRow> {
    read_state(state)
        .into_iter()
        .flat_map(|s| &s.keyword_counters)
        .filter(move |row| row.host == host && row.amount > 0)
}

pub(crate) fn counter_count(state: &GameState, object: ObjectId, kind: CounterV1) -> i32 {
    counter_rows(state, live_link(state, object))
        .find(|r| r.kind == kind)
        .map_or(0, |r| r.amount)
}

pub(crate) fn remove_counter(state: &mut GameState, object: ObjectId, kind: CounterV1) {
    let host = live_link(state, object);
    if let Some(row) = write_state(state)
        .keyword_counters
        .iter_mut()
        .find(|r| r.host == host && r.kind == kind && r.amount > 0)
    {
        row.amount -= 1;
    }
}

pub(crate) fn counter_keywords(state: &GameState, object: ObjectId) -> Keywords {
    if state.objects.get(object).zone != Zone::Battlefield {
        return Keywords::NONE;
    }
    counter_rows(state, live_link(state, object))
        .filter(|row| {
            crate::continuous_characteristics_v1::grant_survives(state, object, row.timestamp)
        })
        .fold(Keywords::NONE, |keys, row| keys | row.kind.keyword())
}

pub(crate) fn add_counter(
    state: &mut GameState,
    target: ObjectId,
    player: PlayerId,
    kind: CounterV1,
    n: i32,
) -> Result<(), String> {
    let amount = crate::doubling_season_v48::counter_amount(
        state,
        target,
        player,
        crate::doubling_season_v48::CounterOriginV48::Effect,
        n,
    )?;
    if amount == 0 {
        return Ok(());
    }
    let host = live_link(state, target);
    let timestamp = crate::engine::next_timestamp(state);
    let rows = &mut write_state(state).keyword_counters;
    if let Some(row) = rows.iter_mut().find(|r| r.host == host && r.kind == kind) {
        row.amount = row
            .amount
            .checked_add(amount)
            .ok_or("keyword counter overflow")?;
        row.timestamp = timestamp;
    } else {
        rows.push(CounterRow {
            host,
            kind,
            amount,
            timestamp,
        });
    }
    Ok(())
}

/// Older rows are retained as last known information for Essence transfer.
/// The host generation keeps them off a returned permanent.
pub(crate) fn transfer_counters(
    state: &mut GameState,
    source: ObjectLinkV4,
    target: ObjectId,
    player: PlayerId,
) -> Result<(), String> {
    let rows = counter_rows(state, source).copied().collect::<Vec<_>>();
    for row in rows {
        add_counter(state, target, player, row.kind, row.amount)?;
    }
    Ok(())
}

fn place_keyword_counters(state: &mut GameState, ctx: &ExecCtx, target: ObjectId, power: bool) {
    use crate::standard_creatures_v1::{place_counters_checked_v1, CounterTransferV1};
    let result = crate::step_bound_v1::staged_transaction_v1(state, |staged| {
        let mut snapshot = CounterTransferV1::default();
        if power {
            snapshot.counters.plus1_plus1 = 1;
            add_counter(staged, target, ctx.controller, CounterV1::Indestructible, 1)?;
        } else {
            snapshot.extras.lifelink = 1;
            add_counter(staged, target, ctx.controller, CounterV1::Flying, 1)?;
            add_counter(staged, target, ctx.controller, CounterV1::Deathtouch, 1)?;
        }
        place_counters_checked_v1(staged, target, ctx.controller, snapshot)
            .ok_or_else(|| "keyword counter placement refused".into())
    });
    match result {
        Ok(()) => {}
        Err(crate::step_bound_v1::StopV1::Crossed(crossed)) => {
            crossed.settle_at(state, ctx.source);
        }
        Err(crate::step_bound_v1::StopV1::Refused(_)) => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
    }
}

/// Waterbend is a ward payment with optional taps, not a generic-mana ward.
/// Capture the particular targeting stack item before collecting any choices.
fn waterbend_triggers(state: &GameState, events: &[CommittedEvent]) -> Vec<PendingTrigger> {
    events
        .iter()
        .filter_map(|event| {
            let CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                targeting_controller,
            } = *event
            else {
                return None;
            };
            let live = state.objects.try_get(target)?;
            if live.zone_change_count != target_zone_change_count
                || live.controller == targeting_controller
                || !active_named(state, target, UNAGI)
            {
                return None;
            }
            Some(crate::eternal_cards_v1::delayed_trigger(
                AbilitySourceContractV4::capture(state, target),
                live.controller,
                op(OpV1::WaterbendWard {
                    ward_target: StackTargetContractV4::of_object(state, target),
                    item: targeting_stack_item,
                }),
            ))
        })
        .collect()
}

fn counter(state: &mut GameState, item: StackItemId) -> Result<(), String> {
    crate::engine::counter_stack_item_by_id(state, item)
        .map(|_| ())
        .map_err(crate::step_bound_v1::StopV1::into_native_v1)
}

fn pay_mana(state: &mut GameState, player: PlayerId, amount: u8) -> Result<(), String> {
    if crate::engine::pay_effect_mana(player, &[], amount, state)
        .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?
    {
        Ok(())
    } else {
        Err("waterbend payment changed".into())
    }
}

fn tappable(state: &GameState, player: PlayerId) -> Vec<ObjectId> {
    battlefield(state)
        .filter(|&id| {
            let live = state.objects.get(id);
            live.controller == player
                && !live.tapped
                && (crate::engine::object_has_type(state, id, CardType::Artifact)
                    || crate::engine::object_has_type(state, id, CardType::Creature))
        })
        .collect()
}

/// A mana source cannot pay a second time as a waterbend tap. When fewer
/// than four permanents are available, check the remaining split exactly.
fn can_waterbend(state: &GameState, player: PlayerId, amount: u8) -> bool {
    if amount == 0 || crate::engine::can_pay_effect_mana(player, &[], amount, state) {
        return true;
    }
    let options = tappable(state, player);
    options.len() >= usize::from(amount)
        || options.into_iter().any(|id| {
            let mut trial = state.clone();
            trial.objects.get_mut(id).tapped = true;
            can_waterbend(&trial, player, amount - 1)
        })
}

fn waterbend(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    remaining: u8,
    path: Vec<u16>,
) -> Result<bool, String> {
    if remaining == 0 {
        return Ok(false);
    }
    let player = continuation.ctx.controller.opponent();
    let can_finish = crate::engine::can_pay_effect_mana(player, &[], remaining, state);
    let options = tappable(state, player);
    let all_legal = options.len() >= usize::from(remaining);
    let bindings = options
        .into_iter()
        .filter(|&id| {
            if all_legal {
                return true;
            }
            let mut trial = state.clone();
            trial.objects.get_mut(id).tapped = true;
            can_waterbend(&trial, player, remaining - 1)
        })
        .map(|object| EffectObjectBinding {
            object,
            expected_zone: Zone::Battlefield,
            expected_zone_change_count: state.objects.get(object).zone_change_count,
        })
        .collect::<Vec<_>>();
    if bindings.is_empty() {
        pay_mana(state, player, remaining)?;
        return Ok(false);
    }
    let choice = E3ChoiceV1 {
        player,
        path,
        kind: E3ChoiceKindV1::PopularW08V1(ChoiceV1::Waterbend { remaining }),
        candidates: bindings.iter().map(|b| Target::Object(b.object)).collect(),
        bindings,
        min: u16::from(!can_finish),
        max: 1,
        ordered: false,
        remaining: continuation.frames.clone(),
    };
    e3::offer(continuation, choice);
    Ok(true)
}
