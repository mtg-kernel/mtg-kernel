//! December field spells and lands, lane 02.
use crate::card_def::{
    CardType, DynamicValueDef, Keywords, Subtype, Supertype, TargetSpec, CARD_DEFS,
};
use crate::effect::{CreatureSacrificeFilter, EffectOp, ExecCtx, ObjectRef, PlayerRef, TargetRef};
use crate::eternal_cards_v1::EternalOpV1;
use crate::eternal_premodern_p1a_v1::legal_object_target;
use crate::event::{self, ProposedEvent};
use crate::ids::ObjectId;
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, ObjectLinkV4, Target, Zone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    // A copy retains the payment choice even after its original spell
    // has left the stack. Key by exact cast incarnation, never by card.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    blighted_spells: Vec<ObjectLinkV4>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    behold: Vec<ObjectLinkV4>,
    // Scoped to the zone-change event. A replacement that redirects the
    // card elsewhere must never mark its next trip to the battlefield.
    #[serde(skip)]
    returning: Option<ObjectLinkV4>,
}

impl std::hash::Hash for StateV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_empty() {
            b"popular-w02/v1".hash(state);
            self.blighted_spells.hash(state);
            self.behold.hash(state);
            self.returning.hash(state);
        }
    }
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.returning.is_none() && self.behold.is_empty() && self.blighted_spells.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    GainIfBlighted,
    RandomDiscardWithDelirium,
    DestroySnowOrColorlessLands,
    ExileForLifeOrCard,
    GiftTappedFish,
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
    let Some(definition) = CARD_DEFS.get(usize::from(source)) else {
        return;
    };
    match (definition.name, spec) {
        ("Break the Ice", TargetSpec::Land) => {
            legal.retain(|target| matches!(target, Target::Object(id) if ice_land(state, *id)))
        }
        ("Persist", TargetSpec::CreatureCardInOwnGraveyard) => legal.retain(|target| {
            let Target::Object(id) = *target else {
                return false;
            };
            let def = &CARD_DEFS[state.objects.get(id).card_def as usize];
            !def.supertypes.contains(&Supertype::Legendary)
        }),
        ("Drown in the Loch", TargetSpec::AnySpellOnStack | TargetSpec::Creature) => {
            legal.retain(|target| {
                let Target::Object(id) = *target else {
                    return false;
                };
                let controller = state.objects.get(id).controller;
                let count = state.players[controller.index()]
                    .graveyard
                    .iter()
                    .filter(|&&card| {
                        let live = state.objects.get(card);
                        !live.v4.is_token && live.spell_copy_origin.is_none()
                    })
                    .count();
                usize::from(crate::engine::object_mana_value(state, id)) <= count
            })
        }
        _ => {}
    }
}

pub(crate) fn apply_entry_counters(
    state: &mut GameState,
    object: ObjectId,
    input: Option<&crate::doubling_season_v48::ReplacementInputV48>,
) {
    if CARD_DEFS[state.objects.get(object).card_def as usize].name == "Theorist's Sanctum" {
        note_sanctum(state, object);
    }
    let live = state.objects.get(object);
    let Some(returning) = state
        .eternal_v1
        .as_ref()
        .and_then(|e| e.popular_w02.returning)
    else {
        return;
    };
    if returning.object != object
        || returning.zone_change_count.checked_add(1) != Some(live.zone_change_count)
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
        OpV1::GainIfBlighted => {
            if ctx.optional_additional_cost_paid
                == Some(crate::card_def::OptionalAdditionalCostDef::BlightOneV1)
                || copied_blight_choice(state, ctx.source)
            {
                crate::effect::execute(
                    &EffectOp::GainLife {
                        player: PlayerRef::Controller,
                        amount: 2,
                    },
                    ctx,
                    state,
                );
            }
        }
        OpV1::RandomDiscardWithDelirium => {
            let Some(player) = crate::eternal_premodern_p1a_v1::legal_player_target(
                ctx,
                state,
                0,
                TargetSpec::TargetOpponent,
            ) else {
                return;
            };
            if crate::eternal_cube_c9c_v1::opponent_effect_cant_cause_discard_or_sacrifice(
                state,
                ctx.controller,
                player,
            ) {
                return;
            }
            let count = if crate::eternal_cards_v1::controller_has_delirium(ctx.controller, state) {
                2
            } else {
                1
            };
            match state.random_hand_cards_v1(player, count) {
                Ok(cards) => crate::engine::commit_discarded_cards(state, &cards),
                Err(_) => {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ctx.source,
                    ))
                }
            }
        }
        OpV1::DestroySnowOrColorlessLands => {
            let lands = state
                .players
                .iter()
                .flat_map(|p| p.battlefield.iter().copied())
                .filter(|&id| ice_land(state, id))
                .collect();
            crate::eternal_premodern_p1a_v1::destroy_batch(state, lands);
        }
        OpV1::ExileForLifeOrCard => {
            let Some(card) = legal_object_target(ctx, state, 0, TargetSpec::CardInGraveyards)
            else {
                return;
            };
            let creature = crate::engine::object_has_type(state, card, CardType::Creature);
            if event::try_propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Exile))
                .is_err()
                || state.engine.halted.is_some()
            {
                return;
            }
            let benefit = if creature {
                EffectOp::GainLife {
                    player: PlayerRef::Controller,
                    amount: 3,
                }
            } else {
                EffectOp::DrawCards {
                    player: PlayerRef::Controller,
                    count: 1,
                }
            };
            crate::effect::execute(&benefit, ctx, state);
        }
        OpV1::GiftTappedFish => {
            let token = crate::card_def::card_id_by_name("Fish Token").expect("blue Fish token");
            let mut gift = ProposedEvent::create_token(token, ctx.controller.opponent());
            if let ProposedEvent::CreateToken(fish) = &mut gift {
                fish.entry_tapped = true;
            }
            event::propose_and_commit(state, gift);
        }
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
            let graveyard_link = ObjectLinkV4 {
                object: card,
                zone_change_count: state.objects.get(card).zone_change_count,
            };
            let previous = state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .popular_w02
                .returning
                .replace(graveyard_link);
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

fn delirium_double_strike() -> EffectOp {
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

fn gift_tapped_fish() -> EffectOp {
    program(OpV1::GiftTappedFish)
}

pub fn flood_maw() -> EffectOp {
    EffectOp::MoveObject {
        object: ObjectRef::Target(0),
        to_zone: Zone::Hand,
    }
}
// In two-player games the other seat is the only possible recipient.
// The announced mode binds the promise and target spec on the stack.
pub fn flood_maw_gift() -> EffectOp {
    EffectOp::Sequence(vec![gift_tapped_fish(), flood_maw()])
}

pub fn cling_to_dust() -> EffectOp {
    program(OpV1::ExileForLifeOrCard)
}

pub fn drown_counter() -> EffectOp {
    crate::eternal_premodern_p2a_v1::dromars_charm_counter()
}

pub fn drown_destroy() -> EffectOp {
    EffectOp::DestroyObject {
        object: ObjectRef::Target(0),
    }
}

pub fn empower_jace() -> EffectOp {
    use crate::eternal_vintage_e7b_v1::E7bOpV1;
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::E7bV1(
        E7bOpV1::EmpowerJaceV1 { amount: 2 },
    )))
}

// Battlefield Jaces come first, then revealable Jace cards in hand.
// Option zero is always the choice to decline.
fn jaces(state: &GameState, land: ObjectId) -> Vec<ObjectId> {
    let player = state.objects.get(land).controller;
    let seat = &state.players[player.index()];
    seat.battlefield
        .iter()
        .copied()
        .filter(|&obj| {
            obj != land
                && state.objects.get(obj).controller == player
                && crate::engine::has_effective_subtype(state, obj, Subtype::Jace)
        })
        .chain(seat.hand.iter().copied().filter(|&obj| {
            CARD_DEFS[state.objects.get(obj).card_def as usize]
                .subtypes
                .contains(&Subtype::Jace)
        }))
        .collect()
}

fn note_sanctum(state: &mut GameState, land: ObjectId) {
    let live = state.objects.get(land);
    if live.zone != Zone::Battlefield
        || live.v4.face_down_v1.is_some()
        || crate::eternal_legacy_e8a_v1::statics::removal_timestamp(state, land).is_some()
    {
        return;
    }
    if jaces(state, land).is_empty() {
        state.objects.get_mut(land).tapped = true;
        return;
    }
    let link = ObjectLinkV4 {
        object: land,
        zone_change_count: live.zone_change_count,
    };
    let queue = &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w02
        .behold;
    if !queue.contains(&link) {
        queue.push(link);
        crate::engine::stage_eternal_entry_owner_v1(state);
    }
}

pub(crate) fn behold_source(state: &GameState) -> Option<ObjectId> {
    state
        .eternal_v1
        .as_ref()?
        .popular_w02
        .behold
        .iter()
        .find_map(|link| {
            let live = state.objects.try_get(link.object)?;
            (live.zone == Zone::Battlefield && live.zone_change_count == link.zone_change_count)
                .then_some(link.object)
        })
}

pub(crate) fn behold_decision(state: &GameState) -> Option<crate::engine::Decision> {
    let source = behold_source(state)?;
    Some(crate::engine::Decision::ChooseEffectOption {
        player: state.objects.get(source).controller,
        source,
        option_count: u16::try_from(jaces(state, source).len() + 1).unwrap_or(u16::MAX),
    })
}

pub(crate) fn answer_behold(state: &mut GameState, option: u16) -> Result<bool, String> {
    let Some(land) = behold_source(state) else {
        return Ok(false);
    };
    if option == 0 {
        state.objects.get_mut(land).tapped = true;
    } else {
        let card = *jaces(state, land)
            .get(usize::from(option - 1))
            .ok_or("invalid Jace to behold")?;
        if state.objects.get(card).zone == Zone::Hand {
            let controller = state.objects.get(land).controller;
            // spellbench-public-reveal: behold reveals the chosen Jace card.
            state.reveal_distinct_hand_card(controller.opponent(), controller, card)?;
        }
    }
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w02
        .behold
        .retain(|link| link.object != land);
    Ok(true)
}

fn ice_land(state: &GameState, id: ObjectId) -> bool {
    use crate::eternal_premodern_p2c_v1::statics::{land_could_produce, pool_colors};
    use crate::mana::ManaColor;
    if !crate::engine::object_has_type(state, id, CardType::Land) {
        return false;
    }
    crate::engine::effective_supertypes(state, id).contains(&Supertype::Snow)
        || land_could_produce(state, state.objects.get(id).controller, id, ManaColor::C)
        || (crate::continuous_characteristics_v1::printed_abilities_active(state, id)
            && pool_colors(state, id).contains(&ManaColor::C))
}

pub fn break_the_ice() -> EffectOp {
    EffectOp::DestroyObject {
        object: ObjectRef::Target(0),
    }
}

pub fn break_the_ice_overload() -> EffectOp {
    program(OpV1::DestroySnowOrColorlessLands)
}

pub fn whispers_of_emrakul() -> EffectOp {
    program(OpV1::RandomDiscardWithDelirium)
}

fn opponent_sacrifices(filter: CreatureSacrificeFilter) -> EffectOp {
    EffectOp::SacrificeCreature {
        player: PlayerRef::Opponent,
        filter,
    }
}

pub fn flare_of_malice() -> EffectOp {
    opponent_sacrifices(CreatureSacrificeFilter::GreatestManaValueCreatureOrPlaneswalkerV1)
}

pub(crate) fn flare_cost_candidate(state: &GameState, id: ObjectId) -> bool {
    !state.objects.get(id).v4.is_token
        && crate::engine::object_has_type(state, id, CardType::Creature)
        && crate::engine::object_color_mask(state, id)
            & crate::card_def::mana_color_mask(crate::mana::ManaColor::B)
            != 0
}

pub(crate) fn blight_total(state: &GameState, id: ObjectId) -> Option<i16> {
    let live = state.objects.get(id);
    if !crate::engine::object_has_type(state, id, CardType::Creature)
        || crate::eternal_sideboard_s1n_v1::prevents_minus1_minus1_counters_on(state, id)
    {
        return None;
    }
    let n = crate::doubling_season_v48::counter_amount(
        state,
        id,
        live.controller,
        crate::doubling_season_v48::CounterOriginV48::Cost,
        1,
    )
    .ok()?;
    live.counters
        .minus1_minus1
        .checked_add(i16::try_from(n).ok()?)
}

pub(crate) fn pay_blight(state: &mut GameState, source: ObjectId, objects: &[ObjectId]) {
    let [id] = objects else {
        unreachable!("validated single blight payment")
    };
    let count = blight_total(state, *id).expect("validated blight recipient");
    state.objects.get_mut(*id).counters.minus1_minus1 = count;
    let cast = ObjectLinkV4 {
        object: source,
        zone_change_count: state.objects.get(source).zone_change_count,
    };
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_w02
        .blighted_spells
        .push(cast);
}

fn copied_blight_choice(state: &GameState, source: ObjectId) -> bool {
    let Some(records) = state
        .eternal_v1
        .as_ref()
        .map(|e| &e.popular_w02.blighted_spells)
    else {
        return false;
    };
    let mut parent = source;
    while let Some(origin) = state.objects.get(parent).spell_copy_origin {
        if !origin.parent_was_copy {
            return records.contains(&ObjectLinkV4 {
                object: origin.parent,
                zone_change_count: origin.parent_stack_zone_change_count,
            });
        }
        if origin.parent.0 >= parent.0 {
            return false;
        }
        parent = origin.parent;
    }
    false
}

pub fn requiting_hex() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DestroyObject {
            object: ObjectRef::Target(0),
        },
        gain_if_blighted(),
    ])
}

fn gain_if_blighted() -> EffectOp {
    program(OpV1::GainIfBlighted)
}

pub fn peek() -> EffectOp {
    crate::eternal_lurrus_v1::gitaxian_probe()
}

pub fn poison_artifact() -> EffectOp {
    opponent_sacrifices(CreatureSacrificeFilter::PermanentType(CardType::Artifact))
}

pub fn poison_enchantment() -> EffectOp {
    opponent_sacrifices(CreatureSacrificeFilter::PermanentType(
        CardType::Enchantment,
    ))
}

pub fn poison_flyer() -> EffectOp {
    opponent_sacrifices(CreatureSacrificeFilter::FlyingCreatureV1)
}
