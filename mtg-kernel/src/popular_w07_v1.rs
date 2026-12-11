//! December 2026 field cards, wave W07.
use crate::card_def::{card_id_by_name, DynamicValueDef};
use crate::card_def::{CardType, Subtype, TargetSpec, CARD_DEFS};
use crate::effect::{
    EffectContinuation, EffectFrame, EffectObjectBinding, EffectOp, ExecCtx, PlayerRef,
};
use crate::engine::{AnyManaTypeV1, PlayOrCast, PlayPermission, PlayPermissionExpiry};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::EternalOpV1;
use crate::eternal_legacy_e9a_v1::live_link;
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::{ManaColor, PaymentPlan, RestrictedManaUnitV1};
use crate::standard_cards_v1::{StandardOpV1, StandardTargetV1};
use crate::state::{GameState, StackItemKind, Target, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

pub(crate) const HEAD: &str = "Head of the Hunt";
const BEZA: &str = "Beza, the Bounding Spring";
const TABLET: &str = "Tablet of Discovery";
const THOR: &str = "Thor, God of Thunder";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TargetV1 {
    OwnEquipmentInstantOrSorcery,
    InstantSorceryOrTrigger,
}

impl TargetV1 {
    const fn spec(self) -> TargetSpec {
        TargetSpec::StandardV1(StandardTargetV1::PopularW07V1(self))
    }

    pub(crate) fn zone(self) -> Zone {
        match self {
            Self::OwnEquipmentInstantOrSorcery => Zone::Graveyard,
            Self::InstantSorceryOrTrigger => Zone::Stack,
        }
    }

    pub(crate) fn matches(self, controller: PlayerId, object: ObjectId, state: &GameState) -> bool {
        let Some(live) = state.objects.try_get(object) else {
            return false;
        };
        if live.zone != self.zone() {
            return false;
        }
        let def = &CARD_DEFS[live.card_def as usize];
        match self {
            Self::InstantSorceryOrTrigger => state
                .stack
                .iter()
                .any(|item| item.source == object && spider_spell(state, item)),
            Self::OwnEquipmentInstantOrSorcery => {
                live.owner == controller
                    && !live.v4.is_token
                    && (def.subtypes.contains(&Subtype::Equipment)
                        || def.has_type(CardType::Instant)
                        || def.has_type(CardType::Sorcery))
            }
        }
    }

    pub(crate) fn legal(
        self,
        controller: PlayerId,
        source: Option<(ObjectId, u32)>,
        prefix: &[Target],
        state: &GameState,
    ) -> Vec<Target> {
        if !prefix.is_empty() {
            return Vec::new();
        }
        match self {
            Self::InstantSorceryOrTrigger => {
                let announced = state
                    .engine
                    .pending_cast
                    .as_ref()
                    .map(|pending| pending.spell);
                state
                    .stack
                    .iter()
                    .filter(|item| item.v4.stack_item_id != crate::ids::StackItemId::default())
                    .filter_map(|item| {
                        if item.kind == StackItemKind::TriggeredAbility {
                            Some(Target::StackItem(item.v4.stack_item_id))
                        } else if Some(item.source) != announced
                            && source.is_none_or(|(id, _)| id != item.source)
                            && spider_spell(state, item)
                        {
                            Some(Target::Object(item.source))
                        } else {
                            None
                        }
                    })
                    .collect()
            }
            Self::OwnEquipmentInstantOrSorcery => state.players[controller.index()]
                .graveyard
                .iter()
                .copied()
                .filter(|&id| self.matches(controller, id, state))
                .map(Target::Object)
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    Beza,
    OutrageousRobbery,
    StrategicBetrayal,
    CoverUp,
    SpiderSense,
    Riverchurn { exhaust: bool },
    HuntWolf,
    BlackSun,
    TeamworkCounter,
    TabletMill,
    ThorExile,
    ThorDamage { mana_value: Option<u16> },
    TabletRestrictedRed,
}

fn op(value: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW07V1(value)))
}

fn leaf(effect: &EffectOp) -> Option<&OpV1> {
    match effect {
        EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW07V1(value))) => {
            Some(value)
        }
        _ => None,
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

fn dream_beavers() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::LoseLife {
            player: PlayerRef::Opponent,
            amount: 1,
        },
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 1,
        },
        EffectOp::Scry {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

const DREAM_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, dream_beavers)];
const BEZA_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, || op(OpV1::Beza))];
const TABLET_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, || op(OpV1::TabletMill))];
const THOR_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, || op(OpV1::ThorExile)),
    trigger(TriggerCondition::CastNoncreatureSpell, || {
        op(OpV1::ThorDamage { mana_value: None })
    }),
];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        "Dream Beavers" => &DREAM_TRIGGERS,
        BEZA => &BEZA_TRIGGERS,
        TABLET => &TABLET_TRIGGERS,
        THOR => &THOR_TRIGGERS,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    if name == "Dream Beavers" && *effect == dream_beavers() {
        return Some(TargetSpec::None);
    }
    match (name, leaf(effect)?) {
        (HEAD, OpV1::HuntWolf) => Some(TargetSpec::None),
        (BEZA, OpV1::Beza) => Some(TargetSpec::None),
        (TABLET, OpV1::TabletMill) => Some(TargetSpec::None),
        (THOR, OpV1::ThorExile) => Some(TargetV1::OwnEquipmentInstantOrSorcery.spec()),
        (THOR, OpV1::ThorDamage { .. }) => Some(TargetSpec::AnyTarget),
        _ => None,
    }
}

pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    if name == HEAD {
        return matches!(leaf(effect), Some(OpV1::HuntWolf));
    }
    name == THOR
        && matches!(
            leaf(effect),
            Some(OpV1::ThorDamage {
                mana_value: Some(_)
            })
        )
}

// Capture the stack characteristics, including announced X. The spell may be
// countered before Thor's trigger resolves.
pub(crate) fn materialize_event(
    effect: &EffectOp,
    event: &CommittedEvent,
    state: &GameState,
) -> Option<EffectOp> {
    let (OpV1::ThorDamage { mana_value: None }, CommittedEvent::SpellCast { spell, .. }) =
        (leaf(effect)?, event)
    else {
        return None;
    };
    let item = state
        .stack
        .iter()
        .find(|item| item.source == *spell && item.kind == StackItemKind::Spell)?;
    Some(op(OpV1::ThorDamage {
        mana_value: Some(crate::engine::stack_spell_mana_value(state, item)),
    }))
}

fn legal(ctx: &ExecCtx, state: &GameState, spec: TargetSpec, index: usize) -> bool {
    if !ctx.target_incarnation_matches(index, state) {
        return false;
    }
    if let Some(source) = ctx.ability_source_contract {
        source.source == ctx.source
            && source.controller == ctx.controller
            && crate::engine::effect_target_is_legal_from_ability_source(
                state,
                source,
                ctx.controller,
                spec,
                &ctx.targets,
                index,
            )
    } else {
        crate::engine::effect_target_is_legal(
            state,
            ctx.source,
            ctx.controller,
            spec,
            &ctx.targets,
            index,
        )
    }
}

fn permit_exiled(
    state: &mut GameState,
    holder: PlayerId,
    object: ObjectId,
    expiry: PlayPermissionExpiry,
    any_type: bool,
) {
    let live = state.objects.get(object);
    if live.zone != Zone::Exile || live.v4.is_token {
        return;
    }
    state.engine.exile_play_permissions.push(PlayPermission {
        without_mana_cost: Default::default(),
        any_mana_type: AnyManaTypeV1(any_type),
        object,
        holder,
        zone_change_generation: live.zone_change_count,
        play_or_cast: if CARD_DEFS[live.card_def as usize].is_playable_land() {
            PlayOrCast::Play
        } else {
            PlayOrCast::Cast
        },
        expiry,
    });
}

pub(crate) fn execute(value: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match value {
        OpV1::OutrageousRobbery => robbery(state, ctx),
        OpV1::SpiderSense => counter_spider_target(state, ctx),
        OpV1::HuntWolf => crate::effect::execute(&token("Wolf Token", 1), ctx, state),
        OpV1::BlackSun => resolve_black_sun(state, ctx),
        OpV1::Riverchurn { .. }
        | OpV1::Beza
        | OpV1::CoverUp
        | OpV1::TeamworkCounter
        | OpV1::StrategicBetrayal => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
        OpV1::TabletMill => mill_and_grant(state, ctx),
        OpV1::TabletRestrictedRed => {
            let unit = RestrictedManaUnitV1 {
                color: ManaColor::R,
                restriction: crate::card_def::ManaSpendRestrictionDef::InstantOrSorcerySpellV1,
                source: live_link(state, ctx.source),
                source_card_def: state.objects.get(ctx.source).card_def,
            };
            event::propose_and_commit(
                state,
                ProposedEvent::RestrictedManaAdd {
                    player: ctx.controller,
                    units: vec![unit; 2],
                    touched_by: Vec::new(),
                },
            );
        }
        OpV1::ThorExile => {
            let Some(&Target::Object(card)) = ctx.targets.first() else {
                return;
            };
            if legal(ctx, state, TargetV1::OwnEquipmentInstantOrSorcery.spec(), 0)
                && event::try_propose_and_commit(
                    state,
                    ProposedEvent::zone_change(card, Zone::Exile),
                )
                .is_ok()
            {
                permit_exiled(
                    state,
                    ctx.controller,
                    card,
                    PlayPermissionExpiry::UntilHoldersNextTurn {
                        holder_turn_started: false,
                    },
                    false,
                );
            }
        }
        OpV1::ThorDamage { mana_value } => {
            let Some(amount) = *mana_value else { return };
            if amount > 0 && legal(ctx, state, TargetSpec::AnyTarget, 0) {
                event::propose_and_commit(
                    state,
                    event::damage_from_exec_ctx_v1(ctx, ctx.targets[0], i32::from(amount)),
                );
            }
        }
    }
}

// A public-zone replacement (e.g. Rest in Peace) doesn't lose track of
// "that card". Bind the destination incarnation, never the library object.
fn mill_and_grant(state: &mut GameState, ctx: &ExecCtx) {
    let holder = ctx.controller;
    let Some(&card) = state.players[holder.index()].library.first() else {
        return;
    };
    let Some(next) = state.objects.get(card).zone_change_count.checked_add(1) else {
        return;
    };
    crate::effect::execute(
        &EffectOp::MillCards {
            player: crate::effect::PlayerRef::Controller,
            count: 1,
        },
        ctx,
        state,
    );
    if crate::step_bound_v1::crossed_v1(state).is_err() || state.engine.halted.is_some() {
        return;
    }
    let live = state.objects.get(card);
    if live.zone_change_count != next {
        return;
    }
    match live.zone {
        Zone::Graveyard => {
            let turn = state.turn_key_v1();
            state
                .standard_v1
                .get_or_insert_with(Default::default)
                .graveyard_casts
                .push((card, next, holder, turn));
        }
        Zone::Exile => permit_exiled(state, holder, card, PlayPermissionExpiry::EndOfTurn, false),
        _ => {}
    }
}

// Among ordinary per-card graveyard grants only Tablet can grant a land
// play. Keep lands out of the repeatable Crucible-style permission checks.
pub(crate) fn granted_land(state: &GameState, player: PlayerId, id: ObjectId) -> bool {
    let Some(standard) = state.standard_v1.as_ref() else {
        return false;
    };
    let live = state.objects.get(id);
    live.zone == Zone::Graveyard
        && live.owner == player
        && CARD_DEFS[live.card_def as usize].is_playable_land()
        && standard.graveyard_casts.contains(&(
            id,
            live.zone_change_count,
            player,
            state.turn_key_v1(),
        ))
}

pub(crate) fn tablet(state: &GameState, source: ObjectId) -> bool {
    crate::full_text_v1::mana_definition(state, source).is_some_and(|def| def.name == TABLET)
        && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
}

pub(crate) fn tablet_choice(state: &GameState, source: ObjectId, choices: &[ManaColor]) -> bool {
    choices.contains(&ManaColor::R) && tablet(state, source)
}

// The explicit red choice remains available even when the bare tap cannot fit.
pub(crate) fn tablet_single_fits(state: &GameState, player: PlayerId) -> bool {
    state.players[player.index()].mana_pool[ManaColor::R.pool_index()] < u8::MAX
}

pub(crate) fn tablet_double_mana() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::TapObject {
            object: crate::effect::ObjectRef::ThisSource,
        },
        op(OpV1::TabletRestrictedRed),
    ])
}

pub(crate) fn restrict_red(state: &mut GameState, player: PlayerId, source: ObjectId, count: u8) {
    let unit = RestrictedManaUnitV1 {
        color: ManaColor::R,
        restriction: crate::card_def::ManaSpendRestrictionDef::InstantOrSorcerySpellV1,
        source: live_link(state, source),
        source_card_def: state.objects.get(source).card_def,
    };
    let seat = &mut state.players[player.index()];
    seat.mana_pool[ManaColor::R.pool_index()] -= count;
    seat.restricted_mana_pool
        .0
        .extend(std::iter::repeat_n(unit, usize::from(count)));
}

// Bind only surviving units. The planner has already distinguished these
// from the starting pool and from other sources' red mana.
pub(crate) fn restrict_tablet_surplus(state: &mut GameState, player: PlayerId, plan: &PaymentPlan) {
    for &source in &plan.tablet_surplus {
        restrict_red(state, player, source, 1);
    }
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(
            self,
            Self::Riverchurn { .. }
                | Self::Beza
                | Self::CoverUp
                | Self::TeamworkCounter
                | Self::StrategicBetrayal
        )
    }
}

pub fn outrageous_robbery() -> EffectOp {
    op(OpV1::OutrageousRobbery)
}
pub fn strategic_betrayal() -> EffectOp {
    op(OpV1::StrategicBetrayal)
}

fn robbery(state: &mut GameState, ctx: &ExecCtx) {
    if !legal(ctx, state, TargetSpec::TargetOpponent, 0) {
        return;
    }
    let holder = ctx.controller;
    let cards = state.players[holder.opponent().index()]
        .library
        .iter()
        .copied()
        .take(usize::from(ctx.x_value))
        .collect::<Vec<_>>();
    if cards.is_empty() {
        return;
    }
    let start = state.engine.event_history.len();
    let batch = cards
        .iter()
        .map(|&card| ProposedEvent::zone_change(card, Zone::Exile))
        .collect();
    if event::try_propose_and_commit_batch(state, batch).is_err() || state.engine.halted.is_some() {
        return;
    }
    let lookers = 1 << holder.index();
    for i in start..state.engine.event_history.len() {
        if let CommittedEvent::ZoneChange {
            object,
            from: Zone::Library,
            to: Zone::Exile,
            ..
        } = state.engine.event_history[i]
        {
            if cards.contains(&object) {
                state
                    .observation_journal
                    .record_visibility_v2(i, object, lookers);
            }
        }
    }
    for card in cards {
        if state.objects.get(card).zone != Zone::Exile {
            continue;
        }
        let link = live_link(state, card);
        state.objects.get_mut(card).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
            disguised: false,
            lookers,
            hidden_by: None,
            hidden_by_source: None,
        });
        permit_exiled(
            state,
            holder,
            card,
            PlayPermissionExpiry::AsLongAsExiled,
            true,
        );
        // Use the same concealed-exile incarnation restoration as Scarlett
        // when an announcement is reversed.
        state
            .eternal_v1
            .get_or_insert_with(Default::default)
            .c7a
            .concealed_exile_cards
            .push(crate::eternal_cube_c7a_v1::ConcealedExileV1 {
                card: link,
                holder,
                flameshape: false,
            });
    }
}

fn token(name: &str, count: i32) -> EffectOp {
    EffectOp::CreateTokensDynamic {
        token_def: card_id_by_name(name).expect("registered token"),
        controller: PlayerRef::Controller,
        count: DynamicValueDef::Fixed(count),
        tapped: false,
    }
}

fn more(state: &GameState, player: PlayerId, ty: CardType) -> bool {
    let count = |who: PlayerId| {
        state.players[who.index()]
            .battlefield
            .iter()
            .filter(|&&id| crate::engine::object_has_type(state, id, ty))
            .count()
    };
    count(player.opponent()) > count(player)
}

fn beza(state: &mut GameState, cont: &mut EffectContinuation, path: Vec<u16>) {
    let ctx = &cont.ctx;
    let us = ctx.controller;
    let them = us.opponent();
    if more(state, us, CardType::Land) {
        crate::effect::execute(&token("Treasure Token", 1), ctx, state);
    }
    if state.players[them.index()].life > state.players[us.index()].life {
        event::propose_and_commit(state, ProposedEvent::life_gain(us, 4));
    }
    if more(state, us, CardType::Creature) {
        crate::effect::execute(&token("Fish Token", 2), ctx, state);
    }
    if state.players[them.index()].hand.len() > state.players[us.index()].hand.len() {
        cont.frames.push(EffectFrame::Program {
            op: EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
            path,
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChoiceV1 {
    CoverCard,
    CoverSearch {
        printing: u16,
    },
    BetrayCreature,
    RiverOrder {
        exhaust: bool,
        active_order: Option<Vec<EffectObjectBinding>>,
    },
}

impl ChoiceV1 {
    pub(crate) fn library_search(&self) -> bool {
        matches!(self, Self::CoverSearch { .. })
    }
    pub(crate) fn chooser_private(&self) -> bool {
        self.library_search() || matches!(self, Self::RiverOrder { .. })
    }
    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        if matches!(self, Self::RiverOrder { .. }) {
            crate::rl::TargetSelectionPurposeV4::LibraryOrder
        } else {
            crate::rl::TargetSelectionPurposeV4::CardSelection
        }
    }
}

fn offer(
    state: &GameState,
    cont: &mut EffectContinuation,
    kind: ChoiceV1,
    player: PlayerId,
    cards: Vec<ObjectId>,
    limits: (u16, u16),
    path: Vec<u16>,
) {
    let choice = E3ChoiceV1 {
        kind: E3ChoiceKindV1::PopularW07V1(kind),
        player,
        candidates: cards.iter().copied().map(Target::Object).collect(),
        bindings: cards
            .into_iter()
            .map(|object| {
                let live = state.objects.get(object);
                EffectObjectBinding {
                    object,
                    expected_zone: live.zone,
                    expected_zone_change_count: live.zone_change_count,
                }
            })
            .collect(),
        min: limits.0,
        max: limits.1,
        ordered: false,
        path,
        remaining: cont.frames.clone(),
    };
    e3::offer(cont, choice);
}

fn betray(state: &mut GameState, player: PlayerId, creature: Option<ObjectId>) {
    let batch = creature
        .into_iter()
        .chain(state.players[player.index()].graveyard.iter().copied())
        .map(|id| ProposedEvent::zone_change(id, Zone::Exile))
        .collect::<Vec<_>>();
    if !batch.is_empty() {
        event::propose_and_commit_batch(state, batch);
    }
}

pub(crate) fn drive(
    state: &mut GameState,
    cont: &mut EffectContinuation,
    value: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    match value {
        OpV1::Riverchurn { exhaust } => {
            return riverchurn(state, cont, *exhaust, [None, None], path)
        }
        OpV1::Beza => beza(state, cont, path),
        OpV1::CoverUp => {
            crate::effect::execute(&EffectOp::DestroyAllCreatures, &cont.ctx, state);
            if cont.ctx.optional_additional_cost_paid
                == Some(
                    crate::card_def::OptionalAdditionalCostDef::CollectEvidence {
                        minimum_mana_value: 6,
                    },
                )
            {
                let controller = cont.ctx.controller;
                let cards = state.players[controller.opponent().index()]
                    .graveyard
                    .iter()
                    .copied()
                    .filter(|&id| is_card(state, id))
                    .collect::<Vec<_>>();
                if !cards.is_empty() {
                    offer(
                        state,
                        cont,
                        ChoiceV1::CoverCard,
                        controller,
                        cards,
                        (1, 1),
                        path,
                    );
                    return Ok(true);
                }
            }
        }
        OpV1::TeamworkCounter => {
            let generic = teamwork_tax(cont);
            cont.frames.push(EffectFrame::Program {
                op: EffectOp::CounterTargetUnlessPaysGeneric {
                    target: crate::effect::TargetRef::Target(0),
                    generic,
                },
                path,
            });
        }
        OpV1::StrategicBetrayal => {
            if !legal(&cont.ctx, state, TargetSpec::TargetOpponent, 0) {
                return Ok(false);
            }
            let player = cont.ctx.controller.opponent();
            let cards = state.players[player.index()]
                .battlefield
                .iter()
                .copied()
                .filter(|&id| crate::engine::object_has_type(state, id, CardType::Creature))
                .collect::<Vec<_>>();
            if cards.is_empty() {
                betray(state, player, None);
            } else {
                offer(
                    state,
                    cont,
                    ChoiceV1::BetrayCreature,
                    player,
                    cards,
                    (1, 1),
                    path,
                );
                return Ok(true);
            }
        }
        other => execute(other, &cont.ctx, state),
    }
    Ok(false)
}

pub(crate) fn finish_selection(
    state: &mut GameState,
    cont: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    kind: &ChoiceV1,
    bindings: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    match kind {
        ChoiceV1::RiverOrder {
            exhaust,
            active_order,
        } => {
            let ordered = if choice.player == state.active_player {
                [Some(bindings), None]
            } else {
                [active_order.clone(), Some(bindings)]
            };
            return riverchurn(state, cont, *exhaust, ordered, choice.path.clone());
        }
        ChoiceV1::CoverCard => {
            let [picked] = bindings.as_slice() else {
                return Err("expected one opposing graveyard card".into());
            };
            let owner = choice.player.opponent();
            let card = state.objects.get(picked.object);
            if card.owner != owner || card.zone != Zone::Graveyard || !is_card(state, picked.object)
            {
                return Err("opposing graveyard card changed".into());
            }
            let printing = card.card_def;
            event::propose_and_commit(
                state,
                ProposedEvent::zone_change(picked.object, Zone::Exile),
            );
            if state.objects.get(picked.object).zone != Zone::Exile {
                return Ok(false);
            }
            for obj in state.players[owner.index()].hand.clone() {
                // spellbench-reviewed-look: Deadly Cover-Up searches the owner's hand.
                state.reveal_distinct_hand_card(choice.player, owner, obj)?;
            }
            let matches = cover_matches(state, owner, printing);
            let limit =
                u16::try_from(matches.len()).map_err(|_| "Cover-Up search exceeds choice width")?;
            offer(
                state,
                cont,
                ChoiceV1::CoverSearch { printing },
                choice.player,
                matches,
                (0, limit),
                choice.path.clone(),
            );
            return Ok(true);
        }
        ChoiceV1::CoverSearch { printing } => {
            let owner = choice.player.opponent();
            let candidates = cover_matches(state, owner, *printing);
            if !choice
                .candidates
                .iter()
                .copied()
                .eq(candidates.into_iter().map(Target::Object))
            {
                return Err("Cover-Up search roster changed".into());
            }
            let shuffle = state
                .preflight_library_shuffle(owner)
                .map_err(|e| e.to_string())?;
            let events = bindings
                .iter()
                .map(|b| ProposedEvent::zone_change(b.object, Zone::Exile))
                .collect::<Vec<_>>();
            if !events.is_empty() {
                event::propose_and_commit_batch(state, events);
            }
            let count = bindings
                .iter()
                .filter(|b| {
                    b.expected_zone == Zone::Hand && state.objects.get(b.object).zone == Zone::Exile
                })
                .count();
            state
                .commit_library_shuffle(owner, shuffle)
                .map_err(|e| e.to_string())?;
            if count > 0 {
                cont.frames.push(EffectFrame::Program {
                    op: EffectOp::DrawCards {
                        player: PlayerRef::Opponent,
                        count: count as u32,
                    },
                    path: choice.path.clone(),
                });
            }
        }
        ChoiceV1::BetrayCreature => {
            let [creature] = bindings.as_slice() else {
                return Err("expected one creature".into());
            };
            if choice.player != cont.ctx.controller.opponent()
                || state.objects.get(creature.object).controller != choice.player
                || !crate::engine::object_has_type(state, creature.object, CardType::Creature)
            {
                return Err("Strategic Betrayal creature changed".into());
            }
            betray(state, choice.player, Some(creature.object));
        }
    }
    Ok(false)
}

pub fn we_say_thee_nay() -> EffectOp {
    op(OpV1::TeamworkCounter)
}

// The announced cost is frozen on the spell, regardless of where the
// creatures that paid it are when the counter resolves.
pub(crate) fn teamwork_tax(cont: &EffectContinuation) -> u8 {
    if cont.resolving_item.v4.cast_method == Some(crate::state::CastMethodV4::Alternative) {
        4
    } else {
        2
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    exhausted: Vec<crate::state::ObjectLinkV4>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    wolf_triggers: Vec<crate::state::AbilitySourceContractV4>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    suppressed: Vec<(crate::state::ObjectLinkV4, u32, u64)>,
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.suppressed.is_empty() && self.wolf_triggers.is_empty() && self.exhausted.is_empty()
    }
}

impl std::hash::Hash for StateV1 {
    fn hash<H: std::hash::Hasher>(&self, hasher: &mut H) {
        if !self.is_empty() {
            self.suppressed.hash(hasher);
            self.wolf_triggers.hash(hasher);
            self.exhausted.hash(hasher);
        }
    }
}

pub fn black_sun() -> EffectOp {
    op(OpV1::BlackSun)
}

pub(crate) fn removal_timestamp(state: &GameState, id: ObjectId) -> Option<u64> {
    let active = &state.eternal_v1.as_ref()?.popular_w07.suppressed;
    if active.is_empty() || state.objects.try_get(id)?.zone != Zone::Battlefield {
        return None;
    }
    let host = live_link(state, id);
    let now = state.turn_key_v1();
    active
        .iter()
        .filter(|&&(link, turn, _)| link == host && turn == now)
        .map(|&(_, _, ts)| ts)
        .max()
}

fn resolve_black_sun(state: &mut GameState, ctx: &ExecCtx) {
    // Determine the set once. A type- or ability-changing effect vanishing
    // during resolution must not change which permanents are destroyed.
    let victims = crate::eternal_legacy_e9a_v1::battlefield(state)
        .filter(|&id| {
            crate::engine::object_has_type(state, id, CardType::Creature)
                && crate::engine::object_mana_value(state, id) <= ctx.x_value
        })
        .collect::<Vec<_>>();
    if victims.is_empty() {
        return;
    }
    let timestamp = crate::engine::next_timestamp(state);
    let now = state.turn_key_v1();
    let entries = victims
        .iter()
        .map(|&id| (live_link(state, id), now, timestamp))
        .collect::<Vec<_>>();
    let suppressions = &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w07
        .suppressed;
    suppressions.retain(|&(_, turn, _)| turn == now);
    suppressions.extend(entries);
    let events = crate::effect::without_regenerated_v1(state, victims)
        .into_iter()
        .map(|id| ProposedEvent::zone_change(id, Zone::Graveyard))
        .collect();
    event::propose_and_commit_batch(state, events);
}

pub fn deadly_cover_up() -> EffectOp {
    op(OpV1::CoverUp)
}

fn is_card(state: &GameState, id: ObjectId) -> bool {
    let card = state.objects.get(id);
    !card.v4.is_token && card.spell_copy_origin.is_none()
}

fn cover_matches(state: &GameState, owner: PlayerId, printing: u16) -> Vec<ObjectId> {
    let name = CARD_DEFS[printing as usize].object_name;
    let seat = &state.players[owner.index()];
    seat.graveyard
        .iter()
        .chain(&seat.hand)
        .chain(&seat.library)
        .copied()
        .filter(|&id| {
            is_card(state, id)
                && CARD_DEFS[state.objects.get(id).card_def as usize].object_name == name
        })
        .collect()
}

pub(crate) fn cover_search(choice: &E3ChoiceV1) -> bool {
    matches!(
        choice.kind,
        E3ChoiceKindV1::PopularW07V1(ChoiceV1::CoverSearch { .. })
    )
}

// Include the full unordered look only in the searching player's decision.
// The selectable roster itself contains just the matching cards.
pub(crate) fn cover_look(
    state: &GameState,
    viewer: PlayerId,
) -> Option<crate::eternal_sideboard_s1a_v1::SurgicalSearchLookV1> {
    let pending = state.engine.pending_effect.as_ref()?;
    let crate::effect::PendingEffectChoice::SelectTargets {
        purpose: crate::effect::EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    } = pending.choice.as_ref()?
    else {
        return None;
    };
    if !cover_search(choice) || choice.player != viewer || pending.ctx.controller != viewer {
        return None;
    }
    let owner = viewer.opponent();
    let seat = &state.players[owner.index()];
    let names = |cards: &[ObjectId]| {
        let mut names = cards
            .iter()
            .map(|&id| {
                CARD_DEFS[state.objects.get(id).card_def as usize]
                    .name
                    .to_owned()
            })
            .collect::<Vec<_>>();
        names.sort_unstable();
        names
    };
    Some(crate::eternal_sideboard_s1a_v1::SurgicalSearchLookV1 {
        owner: owner.into(),
        hand_printings: names(&seat.hand),
        library_printings: names(&seat.library),
    })
}

// Apply this replacement at most once per event. Freeze the source before
// any member of a simultaneous death group moves, including Head itself.
pub(crate) fn redirect_death(
    state: &GameState,
    change: &mut event::ZoneChangeProposed,
) -> Option<crate::state::AbilitySourceContractV4> {
    let victim = state.objects.try_get(change.object)?;
    if change.to_zone != Zone::Graveyard || victim.zone != Zone::Battlefield {
        return None;
    }
    let source = state.players[victim.controller.opponent().index()]
        .battlefield
        .iter()
        .copied()
        .find(|&id| crate::eternal_legacy_e9a_v1::active_named(state, id, HEAD))?;
    if !crate::engine::object_has_type(state, change.object, CardType::Creature) {
        return None;
    }
    change.to_zone = Zone::Exile;
    Some(crate::state::AbilitySourceContractV4::capture(
        state, source,
    ))
}

pub(crate) fn note_hunt(state: &mut GameState, source: crate::state::AbilitySourceContractV4) {
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w07
        .wolf_triggers
        .push(source);
}

pub(crate) fn delayed_triggers(state: &mut GameState) -> Vec<crate::trigger::PendingTrigger> {
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return Vec::new();
    };
    std::mem::take(&mut eternal.popular_w07.wolf_triggers)
        .into_iter()
        .map(|source| {
            crate::eternal_cards_v1::delayed_trigger(source, source.controller, op(OpV1::HuntWolf))
        })
        .collect()
}

pub const SPIDER_TARGET: TargetSpec = TargetV1::InstantSorceryOrTrigger.spec();

pub fn spider_sense() -> EffectOp {
    op(OpV1::SpiderSense)
}

fn spider_spell(state: &GameState, item: &crate::state::StackItem) -> bool {
    item.kind == StackItemKind::Spell
        && (crate::engine::stack_spell_has_type(state, item, CardType::Instant)
            || crate::engine::stack_spell_has_type(state, item, CardType::Sorcery))
}

fn counter_spider_target(state: &mut GameState, ctx: &ExecCtx) {
    if !ctx.target_incarnation_matches(0, state) {
        return;
    }
    let Some(&target) = ctx.targets.first() else {
        return;
    };
    let id = state
        .stack
        .iter()
        .find(|item| match target {
            Target::StackItem(id) => {
                item.v4.stack_item_id == id && item.kind == StackItemKind::TriggeredAbility
            }
            Target::Object(object) => item.source == object && spider_spell(state, item),
            _ => false,
        })
        .map(|item| item.v4.stack_item_id);
    if let Some(id) = id {
        if let Err(crate::step_bound_v1::StopV1::Refused(_)) =
            crate::engine::counter_stack_item_by_id(state, id)
        {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
    }
}

pub fn riverchurn_two() -> EffectOp {
    op(OpV1::Riverchurn { exhaust: false })
}

pub fn riverchurn_exhaust() -> EffectOp {
    op(OpV1::Riverchurn { exhaust: true })
}

fn riverchurn_ability(ability: &crate::card_def::ActivatedAbilityDef) -> bool {
    ability.target_spec == TargetSpec::UpToTwoPlayers
        && matches!(
            leaf(&(ability.effect)()),
            Some(OpV1::Riverchurn { exhaust: true })
        )
}

pub(crate) fn activation_allowed(
    state: &GameState,
    source: ObjectId,
    ability: &crate::card_def::ActivatedAbilityDef,
) -> bool {
    !riverchurn_ability(ability)
        || !state.eternal_v1.as_ref().is_some_and(|data| {
            data.popular_w07
                .exhausted
                .contains(&live_link(state, source))
        })
}

// Exhaust is spent at payment, even if the ability has no targets or is countered.
pub(crate) fn activation_paid(
    state: &mut GameState,
    source: crate::state::AbilitySourceContractV4,
    ability: &crate::card_def::ActivatedAbilityDef,
) {
    if !riverchurn_ability(ability) {
        return;
    }
    let used = &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w07
        .exhausted;
    used.retain(|old| old.object != source.source);
    used.push(crate::state::ObjectLinkV4 {
        object: source.source,
        zone_change_count: source.zone_change_count,
    });
}

fn riverchurn(
    state: &mut GameState,
    cont: &mut EffectContinuation,
    exhaust: bool,
    orders: [Option<Vec<EffectObjectBinding>>; 2],
    path: Vec<u16>,
) -> Result<bool, String> {
    // Read both sizes before either library moves. Reconstruct the bound
    // prefixes on resumption so an order cannot substitute a different card.
    let players = [state.active_player, state.active_player.opponent()];
    let mut groups = players.map(|player| {
        let targeted = cont.ctx.targets.iter().enumerate().any(|(index, target)| {
            *target == Target::Player(player)
                && legal(&cont.ctx, state, TargetSpec::UpToTwoPlayers, index)
        });
        let count = if !targeted {
            0
        } else if exhaust {
            crate::effect::controller_graveyard_card_count(state, player)
        } else {
            2
        };
        state.players[player.index()]
            .library
            .iter()
            .copied()
            .take(count)
            .map(|object| EffectObjectBinding {
                object,
                expected_zone: Zone::Library,
                expected_zone_change_count: state.objects.get(object).zone_change_count,
            })
            .collect::<Vec<_>>()
    });
    if groups.iter().any(Vec::is_empty) {
        if let Some(objects) = groups.into_iter().find(|group| !group.is_empty()) {
            cont.frames.push(EffectFrame::MillLibraryBatch {
                objects,
                order_resolved: false,
                path,
            });
        }
        return Ok(false);
    }

    // Simultaneous mill. Make the two private choices in active-player
    // order, then commit all movements with the same pre-event state.
    for (seat, group) in groups.iter_mut().enumerate() {
        let player = players[seat];
        if group.len() < 2 || !crate::engine::graveyard_order_choice_exposed(state, player) {
            continue;
        }
        let members =
            crate::progenitus_v1::graveyard_members(state, group)?.unwrap_or_else(|| group.clone());
        if members.len() < 2 {
            continue;
        }
        if let Some(ordered) = &orders[seat] {
            if ordered.len() != members.len() || members.iter().any(|card| !ordered.contains(card))
            {
                return Err("Riverchurn mill order changed".into());
            }
            for (slot, card) in group
                .iter_mut()
                .filter(|b| members.contains(b))
                .zip(ordered)
            {
                *slot = *card;
            }
        } else {
            let count = u16::try_from(members.len()).map_err(|_| "Riverchurn order too large")?;
            state.reveal_library_top(player, player, group.len());
            let choice = E3ChoiceV1 {
                kind: E3ChoiceKindV1::PopularW07V1(ChoiceV1::RiverOrder {
                    exhaust,
                    active_order: orders[0].clone(),
                }),
                player,
                candidates: members.iter().map(|b| Target::Object(b.object)).collect(),
                // The active player's chosen order remains bound while
                // the other player answers, outside that player's menu.
                bindings: members
                    .into_iter()
                    .chain(orders[0].iter().flatten().copied())
                    .collect(),
                min: count,
                max: count,
                ordered: true,
                path,
                remaining: cont.frames.clone(),
            };
            e3::offer(cont, choice);
            return Ok(true);
        }
    }
    let tracked = state
        .flat_v9_history_v1
        .as_ref()
        .map(|history| history.tutor);
    let start = state.observation_journal.notes().len();
    let events = groups
        .iter()
        .flatten()
        .map(|b| ProposedEvent::zone_change(b.object, Zone::Graveyard))
        .collect();
    event::try_propose_and_commit_batch(state, events)
        .map_err(|crossed| crossed.into_native_v1())?;
    if let Some(markers) = tracked {
        for (player, group) in players.into_iter().zip(groups) {
            let marker = markers[player.index()];
            if marker.status == crate::flat_v9_history_v1::TutorStatusV1::Tracked {
                crate::flat_v9_history_v1::on_public_mill_completed_v1(
                    state,
                    player,
                    group.len(),
                    start,
                    marker,
                );
            }
        }
    }
    Ok(false)
}
