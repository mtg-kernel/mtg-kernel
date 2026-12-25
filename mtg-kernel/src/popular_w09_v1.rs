//! Two-player card programs for the December 2026 extension, lane 09.

use crate::card_def::{CardType, Keywords, TargetSpec, CARD_DEFS};
use crate::effect::EffectObjectBinding;
use crate::effect::{EffectContinuation, EffectFrame, EffectOp, ExecCtx, ObjectRef, PlayerRef};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::{self, EternalOpV1};
use crate::eternal_legacy_e9a_v1::{battlefield, link_live_in, live_link};
use crate::event::{self, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, Target, Zone};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    JoltedAwake,
    PayEnergyAndReturn,
    AviaryMechanic,
    CullingRitual,
    RitualMana { black: u16, green: u16 },
    ExileCreatures { odd: bool },
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(
            self,
            Self::JoltedAwake | Self::AviaryMechanic | Self::CullingRitual
        )
    }
}

fn op(leaf: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularW09V1(leaf)))
}

pub fn jolted_awake() -> EffectOp {
    op(OpV1::JoltedAwake)
}

fn jolted_candidate(state: &GameState, player: PlayerId, id: ObjectId) -> bool {
    state.objects.try_get(id).is_some_and(|card| {
        let def = &CARD_DEFS[usize::from(card.card_def)];
        card.zone == Zone::Graveyard
            && card.owner == player
            && !card.v4.is_token
            && card.spell_copy_origin.is_none()
            && (def.has_type(CardType::Artifact)
                || crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(def))
    })
}

/// Narrow the optional graveyard slot at announcement and on rechecking the spell.
pub(crate) fn filter_graveyard_targets(
    state: &GameState,
    card_def: u16,
    controller: PlayerId,
    legal: &mut Vec<Target>,
) {
    if (CARD_DEFS[usize::from(card_def)].spell_effect)() == Some(jolted_awake()) {
        legal.retain(|target| matches!(target, Target::Object(id) if jolted_candidate(state, controller, *id)));
    }
}

fn jolted_cost(ctx: &ExecCtx, state: &GameState) -> Option<u16> {
    let Target::Object(id) = *ctx.targets.first()? else {
        return None;
    };
    (ctx.target_incarnation_matches(0, state) && jolted_candidate(state, ctx.controller, id))
        .then(|| crate::engine::object_mana_value(state, id))
}

fn choose(continuation: &mut EffectContinuation, path: Vec<u16>, options: Vec<EffectOp>) {
    continuation.frames.push(EffectFrame::Program {
        op: EffectOp::Choice {
            controller: PlayerRef::Controller,
            options,
        },
        path,
    });
}

pub(crate) fn drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    leaf: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    let ctx = &continuation.ctx;
    match leaf {
        OpV1::JoltedAwake => {
            let cost = jolted_cost(ctx, state);
            if !ctx.targets.is_empty() && cost.is_none() {
                return Ok(false);
            }
            crate::effect::execute(
                &EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::GainEnergy {
                    amount: 2,
                })),
                ctx,
                state,
            );
            // Even paying zero is optional. With no target there is no payment.
            if cost
                .is_some_and(|mv| eternal_cards_v1::energy(state, ctx.controller) >= u32::from(mv))
            {
                choose(
                    continuation,
                    path,
                    vec![op(OpV1::PayEnergyAndReturn), EffectOp::Sequence(vec![])],
                );
            }
        }
        OpV1::AviaryMechanic => {
            let bindings = aviary_candidates(state, ctx);
            if bindings.is_empty() {
                return Ok(false);
            }
            let choice = E3ChoiceV1 {
                kind: E3ChoiceKindV1::PopularW09V1(ChoiceV1::AviaryReturn),
                player: ctx.controller,
                candidates: bindings.iter().map(|b| Target::Object(b.object)).collect(),
                bindings,
                min: 0,
                max: 1,
                ordered: false,
                path,
                remaining: continuation.frames.clone(),
            };
            e3::offer(continuation, choice);
            return Ok(true);
        }
        OpV1::CullingRitual => {
            let destroyed = cull_small_nonlands(state)?;
            if destroyed > 0 {
                // Every distribution is available once. The option index is the green count.
                let options = (0..=destroyed)
                    .map(|green| {
                        op(OpV1::RitualMana {
                            black: destroyed - green,
                            green,
                        })
                    })
                    .collect();
                choose(continuation, path, options);
            }
        }
        other => execute(other, ctx, state),
    }
    Ok(false)
}

pub(crate) fn execute(leaf: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match leaf {
        OpV1::PayEnergyAndReturn => {
            let Some(cost) = jolted_cost(ctx, state) else {
                return;
            };
            let Some(remaining) =
                eternal_cards_v1::energy(state, ctx.controller).checked_sub(u32::from(cost))
            else {
                return;
            };
            state.eternal_v1.get_or_insert_with(Default::default).energy[ctx.controller.index()] =
                remaining;
            crate::effect::execute(
                &EffectOp::MoveObject {
                    object: ObjectRef::Target(0),
                    to_zone: Zone::Battlefield,
                },
                ctx,
                state,
            );
        }
        OpV1::RitualMana { black, green } => {
            let mut colors = vec![ManaColor::B; usize::from(*black)];
            colors.extend(std::iter::repeat_n(ManaColor::G, usize::from(*green)));
            event::propose_and_commit(state, ProposedEvent::mana_add(ctx.controller, colors));
        }
        OpV1::ExileCreatures { odd } => {
            let events = battlefield(state)
                .filter(|&id| crate::engine::object_has_type(state, id, CardType::Creature))
                .filter(|&id| (crate::engine::object_mana_value(state, id) % 2 == 1) == *odd)
                .map(|id| ProposedEvent::zone_change(id, Zone::Exile))
                .collect::<Vec<_>>();
            if !events.is_empty() {
                event::propose_and_commit_batch(state, events);
            }
        }
        OpV1::JoltedAwake | OpV1::AviaryMechanic | OpV1::CullingRitual => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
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

fn shinobi_discard() -> EffectOp {
    // Combat damage to a player in a two-player game can only hit the opponent.
    EffectOp::DiscardCards {
        player: PlayerRef::Opponent,
        count: 2,
    }
}

const SHINOBI: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::DealsCombatDamageToPlayer,
    shinobi_discard,
)];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        "Okiba-Gang Shinobi" => &SHINOBI,
        "Aviary Mechanic" => &AVIARY,
        "Hopeless Nightmare" => &NIGHTMARE,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    triggers_for(name)
        .iter()
        .any(|def| (def.effect)() == *effect)
        .then_some(TargetSpec::None)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChoiceV1 {
    AviaryReturn,
}

impl ChoiceV1 {
    pub(crate) fn chooser_private(&self) -> bool {
        false
    }

    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        crate::rl::TargetSelectionPurposeV4::PermanentSelection
    }
}

fn aviary_candidates(state: &GameState, ctx: &ExecCtx) -> Vec<EffectObjectBinding> {
    battlefield(state)
        .filter_map(|object| {
            let live = state.objects.get(object);
            // A blinked Mechanic is a different permanent even when its arena ID is reused.
            let same_source = object == ctx.source
                && ctx
                    .ability_source_contract
                    .is_none_or(|source| source.zone_change_count == live.zone_change_count);
            (live.controller == ctx.controller && !same_source).then_some(EffectObjectBinding {
                object,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: live.zone_change_count,
            })
        })
        .collect()
}

pub(crate) fn finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    kind: &ChoiceV1,
    bindings: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    match kind {
        ChoiceV1::AviaryReturn => {
            let ctx = &continuation.ctx;
            if choice.player != ctx.controller
                || bindings.len() > 1
                || choice.bindings != aviary_candidates(state, ctx)
            {
                return Err("Aviary Mechanic's return choice changed".into());
            }
            if let Some(selected) = bindings.first() {
                if !choice.bindings.contains(selected) {
                    return Err("Aviary Mechanic must return another permanent you control".into());
                }
                event::propose_and_commit(
                    state,
                    ProposedEvent::zone_change_preserving_known_identity(
                        selected.object,
                        Zone::Hand,
                    ),
                );
            }
        }
    }
    Ok(false)
}

fn aviary_mechanic() -> EffectOp {
    op(OpV1::AviaryMechanic)
}

const AVIARY: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, aviary_mechanic)];

fn nightmare_entry() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DiscardCards {
            player: PlayerRef::Opponent,
            count: 1,
        },
        EffectOp::LoseLife {
            player: PlayerRef::Opponent,
            amount: 2,
        },
    ])
}

fn nightmare_scry() -> EffectOp {
    EffectOp::Scry {
        player: PlayerRef::Controller,
        count: 2,
    }
}

const NIGHTMARE: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, nightmare_entry),
    TriggeredAbilityDef {
        home_zone: Zone::Graveyard,
        ..trigger(TriggerCondition::LeftBattlefieldToGraveyard, nightmare_scry)
    },
];

pub fn sacrifice_nightmare() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::SacrificeSourceV1))
}

pub fn culling_ritual() -> EffectOp {
    op(OpV1::CullingRitual)
}

fn cull_small_nonlands(state: &mut GameState) -> Result<u16, String> {
    let candidates = battlefield(state)
        .filter(|&id| !crate::engine::object_has_type(state, id, CardType::Land))
        .filter(|&id| crate::engine::object_mana_value(state, id) <= 2)
        .filter(|&id| !crate::engine::has_effective_keyword(state, id, Keywords::INDESTRUCTIBLE))
        .collect();
    let doomed = crate::effect::without_regenerated_v1(state, candidates)
        .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
    if doomed.is_empty() {
        return Ok(0);
    }
    let tracked: Vec<_> = doomed.iter().map(|&id| live_link(state, id)).collect();
    let changes = doomed
        .into_iter()
        .map(|id| ProposedEvent::zone_change(id, Zone::Graveyard))
        .collect();
    event::try_propose_and_commit_batch(state, changes)
        .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
    if state.engine.halted.is_some() || crate::graveyard_order_v1::paused(state) {
        return Ok(0);
    }
    // Count original incarnations that left, including tokens and deaths redirected to exile.
    let count = tracked
        .into_iter()
        .filter(|&link| !link_live_in(state, link, Zone::Battlefield))
        .count();
    u16::try_from(count)
        .ok()
        .filter(|&n| n < u16::MAX)
        .ok_or_else(|| "Culling Ritual mana distributions exceed the option range".to_owned())
}

pub fn extinction_event() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            op(OpV1::ExileCreatures { odd: true }),
            op(OpV1::ExileCreatures { odd: false }),
        ],
    }
}

pub fn ashiok_minus_one() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::MillCards {
            player: PlayerRef::Target(0),
            count: 4,
        },
        EffectOp::ExilePlayersGraveyard {
            player: PlayerRef::Opponent,
        },
    ])
}

/// Ordinary searches here ask a player to search their own library. For a
/// multi-zone search performed by the spell's controller, pass the library
/// owner instead. Both the searcher and library must belong to the controller.
pub(crate) fn self_search_blocked(
    state: &GameState,
    controller: PlayerId,
    player: PlayerId,
) -> bool {
    controller == player
        && crate::eternal_legacy_e9a_v1::active_permanents(
            state,
            "Ashiok, Dream Render",
            Some(controller.opponent()),
        )
        .next()
        .is_some()
}

/// A mandatory "then shuffle" survives an impossible search. A shuffle by
/// itself never notifies "whenever a player searches" triggers.
pub(crate) fn shuffle_if_blocked(
    state: &mut GameState,
    controller: PlayerId,
) -> Result<bool, String> {
    if !self_search_blocked(state, controller, controller) {
        return Ok(false);
    }
    state
        .shuffle_library(controller)
        .map_err(|error| error.to_string())?;
    Ok(true)
}

/// Recognize typed search instructions, without treating a look, reveal,
/// shuffle, graveyard search or search by another player as a self-search.
fn searcher(state: &GameState, ctx: &ExecCtx, instruction: &EffectOp) -> Option<PlayerId> {
    use crate::eternal_e5a_v1::E5aOpV1;
    use crate::eternal_legacy_e7a_v1::E7aOpV1;
    use crate::eternal_legacy_e8a_v1::E8aOpV1;
    use crate::eternal_premodern_p1a_v1::P1aOpV1;
    use crate::eternal_premodern_p1b_v1::P1bOpV1;
    match instruction {
        EffectOp::SearchLibraryToHand { player, .. }
        | EffectOp::SearchLibraryToHandUpTo { player, .. }
        | EffectOp::SearchLibraryCardsToDestination { player, .. }
        | EffectOp::SearchLibraryToBattlefieldTapped { player, .. } => {
            Some(ctx.resolve_player(*player, state))
        }
        EffectOp::StandardV1(StandardOpV1::SearchArtifactWithManaValueOneMoreThanSacrificed) => {
            Some(ctx.controller)
        }
        EffectOp::StandardV1(StandardOpV1::EternalV1(leaf)) => match leaf {
            EternalOpV1::E7aV1(E7aOpV1::GhostQuarterSearchV1 { player })
            | EternalOpV1::E8aV1(E8aOpV1::BasicLandSearchTappedV1 { player }) => Some(*player),
            EternalOpV1::E7aV1(E7aOpV1::EngineerSearchV1)
            | EternalOpV1::E8aV1(E8aOpV1::RecruiterSearchV1 | E8aOpV1::StoneforgeSearchV1)
            | EternalOpV1::P1aV1(P1aOpV1::MatronSearchV1)
            | EternalOpV1::P1bV1(P1bOpV1::IntuitionV1 | P1bOpV1::SterlingGroveV1)
            | EternalOpV1::E5aV1(
                E5aOpV1::UginSearchV1 | E5aOpV1::BeseechV1 | E5aOpV1::VampiricV1,
            ) => Some(ctx.controller),
            EternalOpV1::PopularVintageV1(op) => op.searches().then_some(ctx.controller),
            _ => None,
        },
        _ => None,
    }
}

/// Called before a search can expose any library cards. "May search" is
/// represented as a search and a no-op in either order. A preceding optional
/// payment, such as Academy Rector's exile, is a different choice and remains.
pub(crate) fn skip_prohibited_search(
    state: &mut GameState,
    ctx: &ExecCtx,
    instruction: &EffectOp,
) -> Result<bool, String> {
    // The emblem and Forest search share one leaf. Only the search is
    // prohibited. Keep its preceding emblem and its unconditional shuffle.
    if matches!(
        instruction,
        EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::C9cV1(
            crate::eternal_cube_c9c_v1::C9cOpV1::NissaMinusEightV1
        )))
    ) && self_search_blocked(state, ctx.controller, ctx.controller)
    {
        let timestamp = crate::engine::next_timestamp(state);
        state
            .eternal_v1
            .get_or_insert_with(Default::default)
            .c9c
            .nissa_emblems[ctx.controller.index()] = Some(timestamp);
        state
            .shuffle_library(ctx.controller)
            .map_err(|error| error.to_string())?;
        return Ok(true);
    }
    if let EffectOp::Choice { options, .. } = instruction {
        let search = match options.as_slice() {
            [EffectOp::Sequence(empty), other] if empty.is_empty() => other,
            [other, EffectOp::Sequence(empty)] if empty.is_empty() => other,
            _ => return Ok(false),
        };
        return Ok(searcher(state, ctx, search)
            .is_some_and(|player| self_search_blocked(state, ctx.controller, player)));
    }
    if searcher(state, ctx, instruction) == Some(ctx.controller) {
        return shuffle_if_blocked(state, ctx.controller);
    }
    Ok(false)
}
