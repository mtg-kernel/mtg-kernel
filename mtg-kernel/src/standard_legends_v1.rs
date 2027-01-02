//! Rules shared by the Standard legendary creatures. Persistent grants retain
//! exact battlefield incarnations; continuously changing bonuses read the board.
use crate::card_def::{CardType, Keywords, Supertype, CARD_DEFS};
use crate::effect::{EffectObjectBinding, EffectOp, ExecCtx};
use crate::event::{try_propose_and_commit, ProposedEvent};
use crate::event_history_v1::EventKindV1;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{GameState, Target, Zone};
use serde::{Deserialize, Serialize};
pub mod jodah;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
// Preserve the existing Copy program payload and its serialized representation.
#[allow(clippy::large_enum_variant)]
pub enum LegendEffectV1 {
    CountersOnControlledCreatures,
    ProtectControlledLegendaryCreatures,
    SourcePowerCountersAndHaste,
    CounterStackTargetAndDraw,
    DestroyTargetAndDraw,
    SkrelvGrant(crate::mana::ManaColor),
    ProtectTargetFromDeath,
    ReturnBoundPermanent(EffectObjectBinding),
    LagrellaExileTargets,
    CountersOnReturnedPermanent(EffectObjectBinding),
    ShannaPayAndDraw,
    BindJodahCast,
    JodahCastSnapshot(jodah::JodahCastV1),
    GwennaMana(crate::mana::ManaColor, crate::mana::ManaColor),
    GwennaCounterAndUntap,
}

pub(crate) fn has_printed_ability(state: &GameState, object: ObjectId, name: &str) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    let def = &CARD_DEFS[live.card_def as usize];
    live.zone == Zone::Battlefield
        && def.is_executable()
        && def.name == name
        && crate::continuous_characteristics_v1::printed_abilities_active(state, object)
}

pub(crate) fn legendary_creature(state: &GameState, object: ObjectId) -> bool {
    crate::engine::object_has_type(state, object, CardType::Creature)
        && crate::engine::effective_supertypes(state, object).contains(&Supertype::Legendary)
}

#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn jodah_bonus(state: &GameState, recipient: ObjectId) -> i128 {
    let object = state.objects.get(recipient);
    if object.zone != Zone::Battlefield || !legendary_creature(state, recipient) {
        return 0;
    }
    let battlefield = &state.players[object.controller.index()].battlefield;
    let sources = battlefield
        .iter()
        .filter(|&&id| has_printed_ability(state, id, "Jodah, the Unifier"))
        .count();
    let count = battlefield
        .iter()
        .filter(|&&id| legendary_creature(state, id))
        .count();
    // Preserve the historical Jodah helper cap; this patch only makes
    // its intermediate multiplication exact.
    ((sources as i128) * (count as i128)).min(i128::from(i32::MAX))
}

fn binding(state: &GameState, object: ObjectId) -> EffectObjectBinding {
    EffectObjectBinding {
        object,
        expected_zone: Zone::Battlefield,
        expected_zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// The controller of Ertai's legal stack target, captured when it was
/// targeted, before anything counters it.
pub(crate) fn counter_target_controller(ctx: &ExecCtx, state: &GameState) -> Option<PlayerId> {
    let Some(crate::state::StackTargetContractV4::StackItem { controller, .. }) =
        ctx.target_contracts.first().copied()
    else {
        return None;
    };
    ctx.target_incarnation_matches(0, state)
        .then_some(controller)
}

/// Ertai's first mode before its draw: counter the target. The drawer is the
/// target's controller, saved before the counter; `None` draws nothing.
pub(crate) fn counter_stack_target(
    ctx: &ExecCtx,
    state: &mut GameState,
) -> Result<Option<PlayerId>, crate::step_bound_v1::BoundCrossedV1> {
    crate::step_bound_v1::crossed_v1(state)?;
    let Some(controller) = counter_target_controller(ctx, state) else {
        return Ok(None);
    };
    let Some(crate::state::StackTargetContractV4::StackItem { stack_item_id, .. }) =
        ctx.target_contracts.first().copied()
    else {
        return Ok(None);
    };
    match crate::engine::counter_stack_item_by_id(state, stack_item_id) {
        Err(crate::step_bound_v1::StopV1::Crossed(crossed)) => Err(crossed),
        Err(crate::step_bound_v1::StopV1::Refused(_)) => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
            Ok(None)
        }
        Ok(_) => Ok(Some(controller)),
    }
}

/// The current controller of Ertai's legal permanent target.
pub(crate) fn destroy_target_controller(ctx: &ExecCtx, state: &GameState) -> Option<PlayerId> {
    let Some(Target::Object(target)) = ctx.targets.first().copied() else {
        return None;
    };
    ctx.target_incarnation_matches(0, state)
        .then(|| state.objects.get(target).controller)
}

/// Ertai's second mode before its draw: destroy the target. The drawer is
/// its controller, saved before the destruction; `None` draws nothing.
pub(crate) fn destroy_target(
    ctx: &ExecCtx,
    state: &mut GameState,
) -> Result<Option<PlayerId>, crate::step_bound_v1::BoundCrossedV1> {
    crate::step_bound_v1::crossed_v1(state)?;
    let Some(controller) = destroy_target_controller(ctx, state) else {
        return Ok(None);
    };
    crate::effect::execute(
        &EffectOp::DestroyObject {
            object: crate::effect::ObjectRef::Target(0),
        },
        ctx,
        state,
    );
    crate::step_bound_v1::crossed_v1(state)?;
    Ok(Some(controller))
}

pub(crate) fn execute(op: LegendEffectV1, ctx: &ExecCtx, state: &mut GameState) {
    match op {
        LegendEffectV1::GwennaMana(_, _) => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
        LegendEffectV1::GwennaCounterAndUntap => {
            if ctx.ability_source_contract.is_some_and(|source| {
                state.objects.try_get(source.source).is_some_and(|live| {
                    live.zone == Zone::Battlefield
                        && live.zone_change_count == source.zone_change_count
                })
            }) {
                crate::event::add_plus_one_counters(state, ctx.source, ctx.controller, 1)
                    .expect("live Gwenna");
                crate::effect::execute(
                    &EffectOp::UntapObject {
                        object: crate::effect::ObjectRef::ThisSource,
                    },
                    ctx,
                    state,
                );
            }
        }
        LegendEffectV1::ShannaPayAndDraw => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
        LegendEffectV1::ProtectTargetFromDeath => {
            let Some(Target::Object(target)) = ctx.targets.first().copied() else {
                return;
            };
            if !ctx.target_incarnation_matches(0, state)
                || state.objects.get(target).zone != Zone::Battlefield
            {
                return;
            }
            let Some(source) = ctx.ability_source_contract else {
                return;
            };
            state
                .objects
                .get_mut(target)
                .v4
                .melira_protection_v1
                .get_or_insert_with(Vec::new)
                .push(source);
        }
        LegendEffectV1::ReturnBoundPermanent(object) => {
            if state.objects.try_get(object.object).is_some_and(|live| {
                live.zone == Zone::Graveyard
                    && live.zone_change_count == object.expected_zone_change_count
            }) {
                crate::event::propose_and_commit(
                    state,
                    crate::event::ProposedEvent::zone_change(object.object, Zone::Battlefield),
                );
            }
        }
        LegendEffectV1::CountersOnReturnedPermanent(object) => {
            if state.objects.try_get(object.object).is_some_and(|live| {
                live.zone == Zone::Battlefield
                    && live.zone_change_count == object.expected_zone_change_count
            }) {
                crate::event::add_plus_one_counters(state, object.object, ctx.controller, 2)
                    .expect("live returned permanent");
            }
        }
        LegendEffectV1::LagrellaExileTargets => lagrella_exile(ctx, state),
        LegendEffectV1::SkrelvGrant(color) => {
            let Some(Target::Object(target)) = ctx.targets.first().copied() else {
                return;
            };
            if !ctx.target_incarnation_matches(0, state)
                || state.objects.get(target).zone != Zone::Battlefield
            {
                return;
            }
            let timestamp = crate::engine::next_timestamp(state);
            state
                .objects
                .get_mut(target)
                .v4
                .skrelv_grants_v1
                .get_or_insert_with(Vec::new)
                .push(SkrelvGrantV1 { color, timestamp });
        }
        LegendEffectV1::BindJodahCast | LegendEffectV1::JodahCastSnapshot(_) => {}
        LegendEffectV1::CounterStackTargetAndDraw => {
            if let Ok(Some(controller)) = counter_stack_target(ctx, state) {
                crate::event::propose_and_commit(
                    state,
                    crate::event::ProposedEvent::draw(controller),
                );
            }
        }
        LegendEffectV1::DestroyTargetAndDraw => {
            if let Ok(Some(controller)) = destroy_target(ctx, state) {
                crate::event::propose_and_commit(
                    state,
                    crate::event::ProposedEvent::draw(controller),
                );
            }
        }
        LegendEffectV1::CountersOnControlledCreatures => {
            let creatures: Vec<_> = state.players[ctx.controller.index()]
                .battlefield
                .iter()
                .copied()
                .filter(|&id| crate::engine::object_has_type(state, id, CardType::Creature))
                .collect();
            for object in creatures {
                crate::event::add_plus_one_counters(state, object, ctx.controller, 1)
                    .expect("live creature");
            }
        }
        LegendEffectV1::ProtectControlledLegendaryCreatures => {
            let creatures: Vec<_> = state.players[ctx.controller.index()]
                .battlefield
                .iter()
                .copied()
                .filter(|&id| legendary_creature(state, id))
                .map(|id| binding(state, id))
                .collect();
            for object in creatures {
                crate::effect::install_temporary_boost(
                    state,
                    object,
                    1,
                    0,
                    Keywords::INDESTRUCTIBLE,
                );
            }
        }
        LegendEffectV1::SourcePowerCountersAndHaste => {
            let Some(Target::Object(target)) = ctx.targets.first().copied() else {
                return;
            };
            if !ctx.target_incarnation_matches(0, state)
                || state.objects.get(target).zone != Zone::Battlefield
            {
                return;
            }
            let power = ctx
                .ability_source_contract
                .and_then(|contract| {
                    let live = state.objects.try_get(contract.source)?;
                    if live.zone == Zone::Battlefield
                        && live.zone_change_count == contract.zone_change_count
                    {
                        Some(crate::engine::effective_power(state, contract.source))
                    } else {
                        state
                            .engine
                            .event_history
                            .scan_for_v1(&[EventKindV1::PowerBeforeLeavingBattlefield])
                            .iter()
                            .rev()
                            .find_map(|event| match event {
                                crate::event::CommittedEvent::PowerBeforeLeavingBattlefield {
                                    object,
                                    zone_change_count,
                                    power,
                                } if *object == contract.source
                                    && *zone_change_count == contract.zone_change_count =>
                                {
                                    Some(*power)
                                }
                                _ => None,
                            })
                    }
                })
                .unwrap_or(0)
                .max(0);
            crate::event::add_plus_one_counters(state, target, ctx.controller, power)
                .expect("live target");
            crate::effect::execute(
                &EffectOp::GrantKeywordTargetUntilEndOfTurn {
                    object: crate::effect::ObjectRef::Target(0),
                    keyword: Keywords::HASTE,
                },
                ctx,
                state,
            );
        }
    }
}

/// Katilda grants a separate mana ability even to Humans whose own printed
/// abilities have been removed, provided her grant has the later timestamp.
pub(crate) fn katilda_mana_colors(
    state: &GameState,
    object: ObjectId,
) -> Vec<crate::mana::ManaColor> {
    mana_grants_v1(state, object).0
}

/// Split plain tap grants into the existing color menu and distinct actions.
/// A color in the definition always identifies its original ability, even
/// when its condition is false or its cost cannot currently be paid.
pub(crate) fn mana_grants_v1(
    state: &GameState,
    object: ObjectId,
) -> (Vec<crate::mana::ManaColor>, crate::mana::ManaColorSetV1) {
    let colors = granted_mana_colors(state, object);
    let separate = crate::mana::ManaColorSetV1::new();
    #[cfg(feature = "eternal-fixtures")]
    if !colors.is_empty() {
        if crate::eternal_vintage_v1::activations_prohibited(state, object) {
            return (Vec::new(), separate);
        }
        if crate::engine::object_has_type(state, object, CardType::Land)
            && crate::continuous_characteristics_v1::printed_abilities_active(state, object)
        {
            return partition_land_grants(state, object, colors);
        }
    }
    (colors, separate)
}

#[cfg(feature = "eternal-fixtures")]
fn partition_land_grants(
    state: &GameState,
    object: ObjectId,
    mut colors: Vec<crate::mana::ManaColor>,
) -> (Vec<crate::mana::ManaColor>, crate::mana::ManaColorSetV1) {
    use crate::card_def::{ManaAbilityAmountDef, ManaAbilityCostDef, ManaAbilityDef};
    use crate::mana::{Cost, ManaColor, ManaColorSetV1};

    let live = state.objects.get(object);
    let def = &CARD_DEFS[live.card_def as usize];
    let plain = ManaAbilityDef {
        cost: ManaAbilityCostDef::TapSelf,
        amount: ManaAbilityAmountDef::Fixed(1),
        controller_damage: 0,
        max_activations_per_turn: None,
    };
    let mut primary = ManaColorSetV1::new();
    def.primary_mana_ability_choices_into(live.mana_choice_color(), &mut primary);
    let mut separate = ManaColorSetV1::new();
    colors.retain(|&color| {
        let distinct = if primary.contains(color) {
            // Urza's Saga has no tap of its own until chapter I resolves.
            // Before then, Hamlet supplies the sole ordinary colorless tap.
            if color == ManaColor::C
                && !crate::standard_cards_v1::mana_abilities_active(state, object, def)
            {
                return true;
            }
            // Mine and Paradise implement the rest of the ability in the
            // tap observer, outside the generated tap-for-one recipe.
            def.mana_ability_def.is_some_and(|ability| ability != plain)
                || def.conditional_tap_yield.is_some()
                || matches!(
                    def.name,
                    crate::eternal_premodern_p1a_v1::GEMSTONE_MINE
                        | crate::eternal_premodern_p2c_v1::UNDISCOVERED_PARADISE
                )
        } else if let Some((index, ability)) = def
            .additional_mana_abilities
            .iter()
            .enumerate()
            .find(|(_, ability)| ability.colors.contains(&color))
        {
            ability.ability != plain
                || ability.mana_cost != Cost::zero()
                || def
                    .additional_mana_ability_conditions
                    .get(index)
                    .is_some_and(Option::is_some)
        } else if def
            .restricted_mana_abilities
            .iter()
            .any(|ability| ability.colors.contains(&color))
        {
            true
        } else {
            return true;
        };
        if distinct {
            separate.push(color);
        }
        false
    });
    (colors, separate)
}

/// The colors of the tap-for-one mana abilities granted to `object`.
fn granted_mana_colors(state: &GameState, object: ObjectId) -> Vec<crate::mana::ManaColor> {
    use crate::mana::ManaColor;
    // Chrome Mox's "add one mana of any of the exiled card's colors" uses
    // the same granted-color activation (tap, add one).
    #[cfg(feature = "eternal-fixtures")]
    {
        let colors = crate::eternal_cards_v1::e3::imprint_mana_colors(state, object);
        if !colors.is_empty() {
            return colors;
        }
        // Petrified Hamlet: 'Lands with the chosen name have "{T}: Add
        // {C}."' Yavimaya, Cradle of Growth makes each land a Forest. Its
        // reader looks at the printed land only.
        let mut colors = crate::eternal_legacy_e5b_v1::granted_mana_colors(state, object);
        for color in crate::eternal_legacy_e7a_v1::granted_mana_colors(state, object) {
            if !colors.contains(&color)
                && crate::eternal_legacy_e8a_v1::statics::takes_land_types(state, object)
            {
                colors.push(color);
            }
        }
        // Navigator's Compass (wave S1d).
        for color in crate::eternal_sideboard_s1d_v1::statics::granted_mana_colors(state, object) {
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        // Urborg, Tomb of Yawgmoth's Swamps (wave S1c).
        for color in crate::eternal_sideboard_s1c_v1::statics::granted_mana_colors(state, object) {
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        // Harbinger of the Seas' Islands; Valgavoth's Lair's chosen color.
        for color in crate::eternal_legacy_e8a_v1::statics::granted_mana_colors(state, object) {
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        // Chapter I also survives a copy change or land-type setter.
        for color in crate::eternal_vintage_v1::saga_granted_mana_colors(state, object) {
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        // Abundant Growth: 'Enchanted land has "{T}: Add one mana of any
        // color."'
        for color in crate::eternal_pauper_e6b_v1::granted_mana_colors(state, object) {
            if !colors.contains(&color) {
                colors.push(color);
            }
        }
        if !colors.is_empty() {
            return colors;
        }
    }
    let Some(live) = state.objects.try_get(object) else {
        return Vec::new();
    };
    if live.zone != Zone::Battlefield
        || !crate::engine::object_has_type(state, object, CardType::Creature)
        || !crate::engine::has_effective_subtype(state, object, crate::card_def::Subtype::Human)
    {
        return Vec::new();
    }
    let granted = state.players[live.controller.index()]
        .battlefield
        .iter()
        .any(|&source| {
            has_printed_ability(state, source, "Katilda, Dawnhart Prime")
                && crate::continuous_characteristics_v1::grant_survives(
                    state,
                    object,
                    state.objects.get(source).v4.layer_timestamp.unwrap_or(0),
                )
        });
    if !granted {
        return Vec::new();
    }
    let mask = crate::engine::object_color_mask(state, object);
    [
        ManaColor::W,
        ManaColor::U,
        ManaColor::B,
        ManaColor::R,
        ManaColor::G,
    ]
    .into_iter()
    .filter(|&color| mask & crate::card_def::mana_color_mask(color) != 0)
    .collect()
}

pub(crate) fn katilda_protected_from(
    state: &GameState,
    target: ObjectId,
    source: ObjectId,
) -> bool {
    has_printed_ability(state, target, "Katilda, Dawnhart Prime")
        && crate::engine::has_effective_subtype(state, source, crate::card_def::Subtype::Werewolf)
}
pub(crate) fn katilda_protected_from_historical(
    state: &GameState,
    target: ObjectId,
    werewolf: bool,
) -> bool {
    werewolf && has_printed_ability(state, target, "Katilda, Dawnhart Prime")
}
pub(crate) fn hexproof_from_historical_color(
    state: &GameState,
    target: ObjectId,
    color_mask: u8,
    targeter: crate::ids::PlayerId,
) -> bool {
    state.objects.get(target).controller != targeter
        && characteristics(state, target)
            .is_some_and(|facts| facts.hexproof_color_mask & color_mask != 0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SkrelvGrantV1 {
    pub color: crate::mana::ManaColor,
    pub timestamp: u64,
}

/// All of Skrelv's grants are public. Each resolution adds a separate toxic
/// instance; colored hexproof only restricts opponents' sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LegendCharacteristicsV1 {
    pub toxic: u16,
    pub hexproof_color_mask: u8,
    pub cant_be_blocked_by_color_mask: u8,
    pub protection_from_werewolves: bool,
}
pub fn characteristics(state: &GameState, id: ObjectId) -> Option<LegendCharacteristicsV1> {
    let live = state.objects.try_get(id)?;
    if live.zone != Zone::Battlefield {
        return None;
    }
    let mut toxic = u16::from(crate::engine::has_effective_keyword(
        state,
        id,
        Keywords::TOXIC_1,
    ));
    let mut colors = 0;
    for grant in live.v4.skrelv_grants_v1.iter().flatten() {
        // Losing abilities removes toxic and hexproof; the blocking
        // restriction changes combat rules and survives ability removal.
        if crate::continuous_characteristics_v1::grant_survives(state, id, grant.timestamp) {
            toxic = toxic.saturating_add(1);
            colors |= crate::card_def::mana_color_mask(grant.color);
        }
    }
    let cant_be_blocked_by_color_mask = live
        .v4
        .skrelv_grants_v1
        .iter()
        .flatten()
        .fold(0, |mask, grant| {
            mask | crate::card_def::mana_color_mask(grant.color)
        });
    let result = LegendCharacteristicsV1 {
        toxic,
        hexproof_color_mask: colors,
        cant_be_blocked_by_color_mask,
        protection_from_werewolves: has_printed_ability(state, id, "Katilda, Dawnhart Prime"),
    };
    (toxic != 0
        || colors != 0
        || cant_be_blocked_by_color_mask != 0
        || result.protection_from_werewolves)
        .then_some(result)
}
pub fn skrelv_choice() -> EffectOp {
    EffectOp::Choice {
        controller: crate::effect::PlayerRef::Controller,
        options: crate::mana::ManaColor::ALL[..5]
            .iter()
            .copied()
            .map(|color| EffectOp::StandardLegendV1(LegendEffectV1::SkrelvGrant(color)))
            .collect(),
    }
}
pub(crate) fn hexproof_from_color(
    state: &GameState,
    target: ObjectId,
    source: ObjectId,
    source_card_def: u16,
    source_generation: u32,
    targeter: crate::ids::PlayerId,
) -> bool {
    if state.objects.get(target).controller == targeter {
        return false;
    }
    let Some(characteristics) = characteristics(state, target) else {
        return false;
    };
    let source_colors = state
        .objects
        .try_get(source)
        .filter(|live| live.zone_change_count == source_generation)
        .map_or_else(
            || crate::card_def::mana_colors_mask(CARD_DEFS[source_card_def as usize].colors),
            |_| crate::engine::object_color_mask(state, source),
        );
    characteristics.hexproof_color_mask & source_colors != 0
}
pub(crate) fn hexproof_from_color_mask(
    state: &GameState,
    target: ObjectId,
    targeter: crate::ids::PlayerId,
    source_colors: u8,
) -> bool {
    state.objects.get(target).controller != targeter
        && characteristics(state, target)
            .is_some_and(|current| current.hexproof_color_mask & source_colors != 0)
}

pub(crate) fn skrelv_blocks(state: &GameState, attacker: ObjectId, blocker: ObjectId) -> bool {
    characteristics(state, attacker).is_some_and(|c| {
        c.cant_be_blocked_by_color_mask & crate::engine::object_color_mask(state, blocker) != 0
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PoisonPreventionV1(pub bool);
impl PoisonPreventionV1 {
    pub fn is_false(&self) -> bool {
        !self.0
    }
}
impl std::hash::Hash for PoisonPreventionV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.0 {
            std::hash::Hash::hash(&"poison_prevention/v1", state);
        }
    }
}
pub(crate) fn give_poison(
    state: &mut GameState,
    placer: crate::ids::PlayerId,
    player: crate::ids::PlayerId,
    amount: u16,
) {
    if amount == 0 || state.players[player.index()].poison_prevention_v1.0 {
        return;
    }
    let amount = crate::standard_cards_v1::scale_counters(state, placer, i32::from(amount))
        .clamp(0, i32::from(u16::MAX)) as u16;
    let melira = state.players[player.index()]
        .battlefield
        .iter()
        .any(|&id| has_printed_ability(state, id, "Melira, the Living Cure"));
    let amount = if melira {
        state.players[player.index()].poison_prevention_v1.0 = true;
        1
    } else {
        amount
    };
    state.players[player.index()].poison_counters.0 = state.players[player.index()]
        .poison_counters
        .0
        .saturating_add(amount);
}
fn queue_delayed(
    state: &mut GameState,
    source: crate::state::AbilitySourceContractV4,
    effect: LegendEffectV1,
) {
    state
        .legend_pending_v1
        .get_or_insert_with(Vec::new)
        .push(crate::trigger::PendingTrigger {
            controller: source.controller,
            source: source.source,
            effect: EffectOp::StandardLegendV1(effect),
            is_madness_offer: false,
            kicked: false,
            target_spec: crate::card_def::TargetSpec::None,
            targets: vec![],
            target_contracts: vec![],
            placement_ordered: false,
            source_contract: Some(source),
            granted_by: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: vec![],
        });
}
/// Snapshot the protected incarnation before its zone-change reset. Replacement
/// effects have already chosen the destination at this point.
pub(crate) fn before_zone_change(state: &mut GameState, object: ObjectId, to: Zone) {
    if state.objects.get(object).zone != Zone::Battlefield || to != Zone::Graveyard {
        return;
    }
    let live = state.objects.get(object);
    let target = EffectObjectBinding {
        object,
        expected_zone: Zone::Graveyard,
        expected_zone_change_count: live.zone_change_count + 1,
    };
    let grants = live.v4.melira_protection_v1.clone().unwrap_or_default();
    for source in grants {
        queue_delayed(state, source, LegendEffectV1::ReturnBoundPermanent(target));
    }
}
fn lagrella_exile(ctx: &ExecCtx, state: &mut GameState) {
    let Some(source) = ctx.ability_source_contract else {
        return;
    };
    if !state.objects.try_get(source.source).is_some_and(|live| {
        live.zone == Zone::Battlefield && live.zone_change_count == source.zone_change_count
    }) {
        return;
    }
    let mut selected = Vec::new();
    for (index, target) in ctx.targets.iter().enumerate() {
        let Target::Object(id) = *target else {
            continue;
        };
        if !ctx.target_incarnation_matches(index, state)
            || state.objects.get(id).zone != Zone::Battlefield
            || !crate::engine::object_has_type(state, id, CardType::Creature)
        {
            continue;
        }
        let controller = state.objects.get(id).controller;
        // Each target's distinct-controller restriction is rechecked against
        // every other still-existing announced target, independently.
        if ctx.targets.iter().enumerate().any(|(other,target)| other!=index && matches!(target,Target::Object(other_id)
            if ctx.target_incarnation_matches(other,state) && state.objects.get(*other_id).zone==Zone::Battlefield
                && state.objects.get(*other_id).controller==controller)) { continue }
        selected.push((
            id,
            state.objects.get(id).card_def,
            state.objects.get(id).owner,
        ));
    }
    if crate::event::try_propose_and_commit_batch(
        state,
        selected
            .iter()
            .map(|(id, _, _)| crate::event::ProposedEvent::zone_change(*id, Zone::Exile))
            .collect(),
    )
    .is_err()
    {
        return;
    }
    for (id, card_def, owner) in selected {
        let live = state.objects.get(id);
        if live.zone != Zone::Exile {
            continue;
        }
        let generation = live.zone_change_count;
        state
            .engine
            .linked_exile_records
            .push(crate::state::LinkedExileRecordV4 {
                source,
                exiled: id,
                exiled_card_def: card_def,
                exiled_owner: owner,
                exiled_zone_change_count: generation,
            });
        state.objects.get_mut(id).v4.exiled_by = Some(crate::state::ObjectLinkV4 {
            object: source.source,
            zone_change_count: source.zone_change_count,
        });
    }
}
/// Lagrella keeps her records with the others, but returns the cards herself.
pub(crate) fn is_lagrella(card_def: u16) -> bool {
    CARD_DEFS[card_def as usize].name == "Lagrella, the Magpie"
}
/// The duration ends immediately, even if Lagrella's own abilities were lost.
/// Both exiled cards return simultaneously, then counter triggers are queued.
pub(crate) fn return_lagrella_exiles(state: &mut GameState, source_id: ObjectId, generation: u32) {
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return;
    }
    let mut records = Vec::new();
    state.engine.linked_exile_records.retain(|record| {
        if record.source.source == source_id
            && record.source.zone_change_count == generation
            && is_lagrella(record.source.card_def)
        {
            records.push(*record);
            false
        } else {
            true
        }
    });
    records.retain(|record| {
        state.objects.try_get(record.exiled).is_some_and(|live| {
            live.zone == Zone::Exile && live.zone_change_count == record.exiled_zone_change_count
        })
    });
    if records.is_empty() {
        return;
    }
    if crate::event::try_propose_and_commit_batch(
        state,
        records
            .iter()
            .map(|record| {
                crate::event::ProposedEvent::zone_change(record.exiled, Zone::Battlefield)
            })
            .collect(),
    )
    .is_err()
    {
        return;
    }
    for record in records {
        let live = state.objects.get(record.exiled);
        if live.zone == Zone::Battlefield
            && live.controller == record.source.controller
            && live.zone_change_count == record.exiled_zone_change_count + 1
        {
            let target = binding(state, record.exiled);
            queue_delayed(
                state,
                record.source,
                LegendEffectV1::CountersOnReturnedPermanent(target),
            );
        }
    }
}

#[cfg(all(test, feature = "standard-magezero-fixtures"))]
mod tests {
    use super::*;
    #[test]
    fn melira_limits_first_poison_event_and_prevention_survives_her_departure() {
        use crate::ids::PlayerId;
        use crate::state::{GameObject, ObjectStateV4};
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        let mut state = GameState::new_from_libraries(
            &[forest; 20],
            &[forest; 20],
            |id| CARD_DEFS[id as usize].object_name.into(),
            991,
        );
        let def = crate::card_def::card_id_by_name("Melira, the Living Cure").unwrap();
        let melira = state.objects.push(GameObject {
            card_def: def,
            name: CARD_DEFS[def as usize].object_name.into(),
            owner: PlayerId::P0,
            controller: PlayerId::P0,
            zone: Zone::Battlefield,
            tapped: false,
            summoning_sick: false,
            damage: 0,
            counters: Default::default(),
            attachments: vec![],
            v4: ObjectStateV4::from_card_def(def),
            spell_copy_origin: None,
            plotted_turn: None,
            zone_change_count: 0,
        });
        state.players[0].battlefield.push(melira);
        give_poison(&mut state, PlayerId::P1, PlayerId::P0, 3);
        assert_eq!(state.players[0].poison_counters.0, 1);
        assert!(state.players[0].poison_prevention_v1.0);
        crate::event::propose_and_commit(
            &mut state,
            crate::event::ProposedEvent::zone_change(melira, Zone::Graveyard),
        );
        give_poison(&mut state, PlayerId::P1, PlayerId::P0, 4);
        assert_eq!(state.players[0].poison_counters.0, 1);
        state.players[0].poison_prevention_v1.0 = false;
        give_poison(&mut state, PlayerId::P1, PlayerId::P0, 2);
        assert_eq!(state.players[0].poison_counters.0, 3);
    }
}

/// Fifteen canonical unordered color pairs are definition-owned choices for
/// Gwenna's one mana ability. They resolve immediately, without using stack.
pub(crate) fn activate_gwenna_mana(
    state: &mut GameState,
    player: crate::ids::PlayerId,
    source: ObjectId,
    index: u8,
) -> Result<bool, crate::step_bound_v1::StopV1> {
    let live = state.objects.get(source);
    let Some(ability) =
        crate::engine::resolved_activated_ability(live.card_def, index, state, source)
    else {
        return Ok(false);
    };
    let EffectOp::StandardLegendV1(LegendEffectV1::GwennaMana(first, second)) = (ability.effect)()
    else {
        return Ok(false);
    };
    let grant = crate::standard_cards_v1::capture_cauldron_grant(state, source, index);
    let link = crate::state::ObjectLinkV4 {
        object: source,
        zone_change_count: live.zone_change_count,
    };
    // The two creature-only units never occupy ordinary pool slots.
    // Publish them together with the same ManaAdded receipt, even if the
    // ordinary pool of either color is already full.
    let units = [first, second]
        .into_iter()
        .map(|color| crate::mana::RestrictedManaUnitV1 {
            color,
            restriction: crate::card_def::ManaSpendRestrictionDef::CreatureSpellOrCreatureAbility,
            source: link,
            source_card_def: live.card_def,
        })
        .collect();
    crate::engine::pay_creature_tap(state, player, source, ability.cost, None)?;
    try_propose_and_commit(state, ProposedEvent::tap(source))?;
    try_propose_and_commit(
        state,
        ProposedEvent::RestrictedManaAdd {
            player,
            units,
            touched_by: Vec::new(),
        },
    )?;
    if let Some(grant) = grant.0 {
        crate::standard_cards_v1::note_cauldron_activation(state, grant);
    }
    state.engine.priority_passes = [false, false];
    state.engine.mana_ability_activations += 1;
    state.engine.last_mana_ability_activator = Some(player);
    Ok(true)
}
