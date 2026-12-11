//! December 2026 field sample. Restrictions and replacements use the same
//! continuous characteristics, payment planner and event batches as Eternal.
use crate::card_def::{mana_color_mask, CardDef, TargetSpec};
use crate::effect::{EffectOp, ExecCtx, ImpulseDuration, ObjectRef, PlayerRef, TargetRef};
use crate::eternal_cards_v1::{EternalOpV1, EternalTriggerV1};
use crate::eternal_legacy_e9a_v1::{active_named, active_permanents};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::{Cost, ManaColor, Pip};
use crate::standard_cards_v1::{StandardOpV1, StandardTargetV1, StandardTriggerV1};
use crate::state::{AbilitySourceContractV4, GameState, Step, Zone};
use crate::trigger::{PendingTrigger, TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

const CHARMAW: &str = "Obsidian Charmaw";
const SANCTIFIER: &str = "Sanctifier en-Vec";

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    ExileBlackRedGraveyardCards,
    FirebendingFour,
    RegenerateArtifact,
    ReturnTitan,
    ModularCounters,
    CounterOnSource,
}

fn op(value: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW03V1(value)))
}

pub(crate) fn cast_prohibited(state: &GameState, player: PlayerId) -> bool {
    state.players[player.index()].spells_cast_this_turn > 0
        && active_permanents(state, "High Noon", None).next().is_some()
}

pub(crate) fn spell_cost_reduction(state: &GameState, def: &CardDef, player: PlayerId) -> u32 {
    if def.name != CHARMAW {
        return 0;
    }
    use crate::eternal_premodern_p2c_v1::statics::land_could_produce;
    let opponent = player.opponent();
    // Inspect current controllers across both battlefield indexes. Count
    // each eligible land once. Pools alone cannot bootstrap C (CR 106.7).
    let mut sources = 0;
    let mut pools = 0;
    for land in crate::eternal_legacy_e9a_v1::battlefield(state) {
        if land_could_produce(state, opponent, land, ManaColor::C) {
            sources += 1;
        } else if state.objects.get(land).controller == opponent
            && active_named(state, land, "Reflecting Pool")
            && crate::engine::object_has_type(state, land, crate::card_def::CardType::Land)
        {
            pools += 1;
        }
    }
    if sources == 0 {
        0
    } else {
        sources + pools
    }
}

fn black_red() -> u8 {
    mana_color_mask(ManaColor::B) | mana_color_mask(ManaColor::R)
}

pub(crate) fn protection_mask(state: &GameState, host: ObjectId) -> u8 {
    if active_named(state, host, SANCTIFIER) {
        crate::text_color_change_v1::text_color_mask(state, host, black_red())
    } else {
        0
    }
}

/// Apply before the object changes zones, including when Sanctifier and
/// another permanent would leave together. Tokens count as permanents.
pub(crate) fn replaces_graveyard_entry(state: &GameState, object: ObjectId) -> bool {
    let live = state.objects.get(object);
    if live.v4.is_token && !matches!(live.zone, Zone::Battlefield | Zone::Stack) {
        return false;
    }
    active_permanents(state, SANCTIFIER, None).any(|source| {
        crate::engine::object_color_mask(state, object) & protection_mask(state, source) != 0
    })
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

pub fn destroy_target() -> EffectOp {
    EffectOp::DestroyObject {
        object: ObjectRef::Target(0),
    }
}

fn sanctifier_enters() -> EffectOp {
    op(OpV1::ExileBlackRedGraveyardCards)
}

const CHARMAW_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, destroy_target)];
const SANCTIFIER_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, sanctifier_enters)];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        "Weapons Manufacturing" => &MANUFACTURING_TRIGGERS,
        RAVAGER => &RAVAGER_TRIGGERS,
        MUNITIONS => &MUNITIONS_TRIGGERS,
        ROKU => &ROKU_TRIGGERS,
        DRAGON => &DRAGON_TRIGGERS,
        CHARMAW => &CHARMAW_TRIGGERS,
        SANCTIFIER => &SANCTIFIER_TRIGGERS,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    if delayed_effect_matches(name, effect) {
        return Some(TargetSpec::None);
    }
    if name == ROKU && (*effect == roku_one() || *effect == roku_two() || *effect == roku_three()) {
        return Some(TargetSpec::None);
    }
    triggers_for(name)
        .iter()
        .any(|trigger| (trigger.effect)() == *effect)
        .then_some(match name {
            RAVAGER => MODULAR_TARGET,
            MUNITIONS => TargetSpec::AnyTarget,
            CHARMAW => TargetSpec::StandardV1(StandardTargetV1::OpponentNonbasicLandV1),
            _ => TargetSpec::None,
        })
}

pub(crate) fn execute(value: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match value {
        OpV1::ModularCounters => put_modular_counters(ctx, state),
        OpV1::CounterOnSource => {
            // "This creature" still refers to this incarnation if an
            // intervening Swift Reconfiguration made it a noncreature.
            let Some(source) = ctx.ability_source_contract else {
                return;
            };
            let live = state.objects.get(source.source);
            if live.zone == Zone::Battlefield && live.zone_change_count == source.zone_change_count
            {
                put_counters(ctx, state, source.source, 1);
            }
        }
        OpV1::ReturnTitan => {
            if let Some(contract) = ctx.ability_source_contract {
                let card = state.objects.get(contract.source);
                if contract.zone == Zone::Graveyard
                    && card.zone == contract.zone
                    && card.zone_change_count == contract.zone_change_count
                {
                    event::propose_and_commit(
                        state,
                        ProposedEvent::zone_change(contract.source, Zone::Hand),
                    );
                }
            }
        }
        OpV1::RegenerateArtifact => {
            if let Some(artifact) =
                crate::eternal_premodern_p1b_v1::legal_object_target_from_ability_source(
                    ctx,
                    state,
                    0,
                    TargetSpec::ArtifactPermanent,
                )
            {
                crate::eternal_vintage_e7b_v1::statics::add_regeneration_shield(state, artifact);
            }
        }
        OpV1::FirebendingFour => add_firebending(state, ctx),
        OpV1::ExileBlackRedGraveyardCards => {
            let mask = crate::text_color_change_v1::resolving_color_mask(state, ctx, black_red());
            let events = state
                .players
                .iter()
                .flat_map(|seat| seat.graveyard.iter().copied())
                .filter(|&card| crate::engine::object_color_mask(state, card) & mask != 0)
                .map(|card| ProposedEvent::zone_change(card, Zone::Exile))
                .collect();
            event::propose_and_commit_batch(state, events);
        }
    }
}

// The Legend of Roku and its Dragon token.
const ROKU: &str = "The Legend of Roku";
const DRAGON: &str = "Dragon Firebending 4 Token";
const ROKU_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    face_index: 1,
    ..trigger(TriggerCondition::Attacks, firebending)
}];
const DRAGON_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Attacks, firebending)];

pub fn roku_one() -> EffectOp {
    EffectOp::ImpulseDraw {
        count: 3,
        duration: ImpulseDuration::UntilOwnersNextTurn,
    }
}

pub fn roku_two() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: [
            ManaColor::W,
            ManaColor::U,
            ManaColor::B,
            ManaColor::R,
            ManaColor::G,
        ]
        .into_iter()
        .map(|color| EffectOp::AddMana {
            player: PlayerRef::Controller,
            colors: vec![color],
        })
        .collect(),
    }
}

pub fn roku_three() -> EffectOp {
    EffectOp::TransformSagaSource
}

pub fn create_dragon() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name(DRAGON).expect("Roku's token"),
        controller: PlayerRef::Controller,
    }
}

pub(crate) fn avatar_is_legendary(state: &GameState, id: ObjectId) -> bool {
    let object = state.objects.get(id);
    object.zone == Zone::Battlefield
        && object.v4.face_index == 1
        && object.v4.face_down_v1.is_none()
        && crate::eternal_legacy_e9a_v1::definition_name(state, id) == Some(ROKU)
}

fn firebending() -> EffectOp {
    op(OpV1::FirebendingFour)
}

/// Units already included in the ordinary red mana pool. The payment
/// planner can spend them for any purpose, even after their source leaves.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    firebending: [u8; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    exiles: Vec<(ObjectId, AbilitySourceContractV4)>,
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.firebending == [0; 2] && self.exiles.is_empty()
    }
}

impl Hash for StateV1 {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        if !self.is_empty() {
            b"popular-w03/v1".hash(hasher);
            self.firebending.hash(hasher);
            self.exiles.hash(hasher);
        }
    }
}

fn add_firebending(state: &mut GameState, ctx: &ExecCtx) {
    let seat = ctx.controller.index();
    if state.players[seat].mana_pool[ManaColor::R.pool_index()]
        .checked_add(4)
        .is_none()
    {
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            ctx.source,
        ));
        return;
    }
    if event::try_propose_and_commit(
        state,
        ProposedEvent::mana_add(ctx.controller, vec![ManaColor::R; 4]),
    )
    .is_ok()
    {
        state
            .eternal_v1
            .get_or_insert_with(Default::default)
            .popular_w03
            .firebending[seat] += 4;
    }
}

/// When mana of the same color is indistinguishable to the planner, spend
/// the ordinary units that expire first. Never restore units spent earlier.
pub(crate) fn after_payment(state: &mut GameState, player: PlayerId) {
    if let Some(eternal) = &mut state.eternal_v1 {
        let seat = player.index();
        let units = &mut eternal.popular_w03.firebending[seat];
        *units = (*units).min(state.players[seat].mana_pool[ManaColor::R.pool_index()]);
    }
}

/// After the usual pool clear, retain just these units within this combat.
/// The first-strike and normal damage steps can both have priority.
pub(crate) fn after_pool_clear(state: &mut GameState, next: Step) {
    let Some(eternal) = &mut state.eternal_v1 else {
        return;
    };
    let units = &mut eternal.popular_w03.firebending;
    if matches!(
        next,
        Step::DeclareBlockers | Step::CombatDamage | Step::EndCombat
    ) {
        for (seat, &amount) in state.players.iter_mut().zip(units.iter()) {
            seat.mana_pool[ManaColor::R.pool_index()] = amount;
        }
    } else {
        *units = [0; 2];
    }
}

// Ketramose, the New Dawn.
const KETRAMOSE: &str = "Ketramose, the New Dawn";

fn real_card(state: &GameState, id: ObjectId) -> bool {
    let card = state.objects.get(id);
    !card.v4.is_token
        && card.spell_copy_origin.is_none()
        && !crate::card_def::CARD_DEFS[card.card_def as usize].is_token
}

pub(crate) fn cant_attack_or_block(state: &GameState, id: ObjectId) -> bool {
    active_named(state, id, KETRAMOSE)
        && state
            .exile
            .iter()
            .copied()
            .filter(|&card| real_card(state, card))
            .nth(6)
            .is_none()
}

fn ketramose_draw() -> EffectOp {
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

fn observers(state: &GameState) -> Vec<AbilitySourceContractV4> {
    active_permanents(state, KETRAMOSE, Some(state.active_player))
        .map(|id| AbilitySourceContractV4::capture(state, id))
        .collect()
}

/// Single zone changes capture the observer before the move. This includes
/// Ketramose's own exile and remembers control if it changes before priority.
pub(crate) fn note_move(state: &mut GameState, object: ObjectId, from: Zone, to: Zone) {
    if to != Zone::Exile
        || !matches!(from, Zone::Graveyard | Zone::Battlefield)
        || !real_card(state, object)
    {
        return;
    }
    let sources = observers(state);
    queue_exile(state, object, sources);
}

fn queue_exile(state: &mut GameState, object: ObjectId, sources: Vec<AbilitySourceContractV4>) {
    if !sources.is_empty() {
        state
            .eternal_v1
            .get_or_insert_with(Default::default)
            .popular_w03
            .exiles
            .extend(sources.into_iter().map(|source| (object, source)));
    }
}

/// Several distinct exile instructions can be collected at one priority
/// checkpoint. Coalesce only the actual members of a simultaneous group,
/// using the battlefield before the first departure, including replacements.
pub(crate) struct ExileBatch {
    start: usize,
    queued: usize,
    members: Vec<ObjectId>,
    sources: Vec<AbilitySourceContractV4>,
}

impl ExileBatch {
    pub(crate) fn capture(state: &GameState, events: &[ProposedEvent]) -> Self {
        let members = events
            .iter()
            .filter_map(|event| {
                let ProposedEvent::ZoneChange(change) = event else {
                    return None;
                };
                let id = change.object;
                (matches!(
                    state.objects.get(id).zone,
                    Zone::Battlefield | Zone::Graveyard
                ) && real_card(state, id))
                .then_some(id)
            })
            .collect::<Vec<_>>();
        Self {
            start: state.engine.event_log.len(),
            queued: state
                .eternal_v1
                .as_ref()
                .map_or(0, |e| e.popular_w03.exiles.len()),
            sources: if members.is_empty() {
                Vec::new()
            } else {
                observers(state)
            },
            members,
        }
    }

    pub(crate) fn finish(self, state: &mut GameState) {
        if self.members.is_empty() {
            return;
        }
        let mut unprocessed = self.members;
        let mut moved = Vec::new();
        for event in state.engine.event_log.iter().skip(self.start) {
            let CommittedEvent::ZoneChange {
                object, from, to, ..
            } = *event
            else {
                continue;
            };
            let Some(pos) = unprocessed.iter().position(|&id| id == object) else {
                continue;
            };
            unprocessed.swap_remove(pos);
            if to == Zone::Exile && matches!(from, Zone::Battlefield | Zone::Graveyard) {
                moved.push(object);
            }
        }
        if let Some(&first) = moved.first() {
            if let Some(eternal) = &mut state.eternal_v1 {
                let mut index = 0;
                eternal.popular_w03.exiles.retain(|(id, _)| {
                    let keep = index < self.queued || !moved.contains(id);
                    index += 1;
                    keep
                });
            }
            queue_exile(state, first, self.sources);
        }
    }
}

pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    name == KETRAMOSE && *effect == ketramose_draw()
}

pub(crate) fn delayed_triggers(
    state: &mut GameState,
    _events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    let Some(eternal) = &mut state.eternal_v1 else {
        return Vec::new();
    };
    std::mem::take(&mut eternal.popular_w03.exiles)
        .into_iter()
        .map(|(_, source)| {
            crate::eternal_cards_v1::delayed_trigger(source, source.controller, ketramose_draw())
        })
        .collect()
}

// An untapped Winter Orb is stricter and supplies the choice when both apply.
pub(crate) fn winter_moon(state: &GameState) -> Option<ObjectId> {
    active_permanents(state, "Winter Moon", None).next()
}

pub(crate) fn hold_for_moon(state: &GameState, source: ObjectId, land: ObjectId) -> bool {
    crate::eternal_legacy_e9a_v1::definition_name(state, source) != Some("Winter Moon")
        || !crate::engine::effective_supertypes(state, land)
            .contains(&crate::card_def::Supertype::Basic)
}

// Artifact spells and permanents.
pub fn regenerate_artifact() -> EffectOp {
    op(OpV1::RegenerateArtifact)
}

pub(crate) fn replicate_cost(name: &str) -> Option<Cost> {
    (name == "Shattering Spree").then_some(Cost {
        pips: &[Pip::Colored(ManaColor::R)],
        generic: 0,
        x_count: 0,
    })
}

const MUNITIONS: &str = "Munitions";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerV1 {
    ControlledNontokenArtifactEnters,
}

const MANUFACTURING_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(StandardTriggerV1::EternalV1(
        EternalTriggerV1::PopularW03V1(TriggerV1::ControlledNontokenArtifactEnters),
    )),
    create_munitions,
)];
const MUNITIONS_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::LeftBattlefield, munitions_damage)];

fn create_munitions() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name(MUNITIONS).expect("Munitions token"),
        controller: PlayerRef::Controller,
    }
}

fn munitions_damage() -> EffectOp {
    EffectOp::DealDamage {
        target: TargetRef::Target(0),
        amount: 2,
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
        TriggerV1::ControlledNontokenArtifactEnters => {
            let CommittedEvent::ZoneChange {
                object,
                to: Zone::Battlefield,
                ..
            } = events[index]
            else {
                return false;
            };
            let entrant = state.objects.get(object);
            !entrant.v4.is_token
                && entrant.controller == state.objects.get(source).controller
                && crate::engine::object_has_type(
                    state,
                    object,
                    crate::card_def::CardType::Artifact,
                )
        }
    }
}

pub fn return_titan() -> EffectOp {
    op(OpV1::ReturnTitan)
}

/// The ordinary graveyard payment helper has validated both directions of
/// the zone index. Titan asks for artifact cards and never says "other".
/// If it pays for itself the captured graveyard incarnation no longer exists.
pub(crate) fn titan_graveyard_cost(state: &GameState, source: ObjectId) -> bool {
    state
        .objects
        .try_get(source)
        .is_some_and(|live| live.zone == Zone::Graveyard)
        && crate::eternal_legacy_e9a_v1::definition_name(state, source) == Some("Salvage Titan")
}

pub(crate) fn titan_payment_candidates(
    state: &GameState,
    cards: Vec<ObjectId>,
    chosen: &[ObjectId],
) -> Option<Vec<ObjectId>> {
    let mut artifacts = cards
        .into_iter()
        .filter(|&id| {
            crate::engine::object_has_type(state, id, crate::card_def::CardType::Artifact)
        })
        .collect::<Vec<_>>();
    for selected in chosen {
        let index = artifacts.iter().position(|id| id == selected)?;
        artifacts.remove(index);
    }
    Some(artifacts)
}

// Modular 1. Entry counters use CardDef's replacement, and the death
// trigger reads the battlefield incarnation's final count (CR 702.43).
const RAVAGER: &str = "Arcbound Ravager";
const MODULAR_TARGET: TargetSpec = TargetSpec::StandardV1(StandardTargetV1::ArtifactCreatureV1);
const RAVAGER_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::LeftBattlefieldToGraveyard,
    modular_choice,
)];

pub(crate) fn reads_counter_lki(card_def: u16) -> bool {
    crate::card_def::CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|def| def.name == RAVAGER)
}

pub fn ravager_counter() -> EffectOp {
    op(OpV1::CounterOnSource)
}

fn modular_choice() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![op(OpV1::ModularCounters), EffectOp::Sequence(vec![])],
    }
}

fn put_modular_counters(ctx: &ExecCtx, state: &mut GameState) {
    let Some(source) = ctx.ability_source_contract else {
        return;
    };
    let Some(target) = crate::eternal_premodern_p1b_v1::legal_object_target_from_ability_source(
        ctx,
        state,
        0,
        MODULAR_TARGET,
    ) else {
        return;
    };
    let Some(count) = state
        .counter_lki_for(source.source, source.zone_change_count)
        .map(|counters| counters.plus1_plus1)
        .filter(|count| *count > 0)
    else {
        return;
    };
    put_counters(ctx, state, target, count);
}

fn put_counters(ctx: &ExecCtx, state: &mut GameState, target: ObjectId, count: i32) {
    if event::add_plus_one_counters(state, target, ctx.controller, count).is_err() {
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            ctx.source,
        ));
    }
}
