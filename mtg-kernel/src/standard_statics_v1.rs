//! Static abilities of the MageZero Standard family G creatures. Every query
//! here is recomputed from the live board, like the existing self and lord
//! boosts in `engine`, and only exists in `standard-magezero-fixtures`
//! builds.

use crate::card_def::{CardType, Keywords, Subtype, CARD_DEFS};
use crate::ids::ObjectId;
use crate::state::{GameState, Zone};

fn battlefield_definition_name(state: &GameState, id: ObjectId) -> Option<&'static str> {
    permanent_definition_name(state, id)
        .filter(|_| crate::continuous_characteristics_v1::printed_abilities_active(state, id))
}

/// The name above even if the permanent lost its printed abilities, for
/// callers that ask about them only once the name matters. A face-down
/// permanent has none, and its definition is not read.
fn permanent_definition_name(state: &GameState, id: ObjectId) -> Option<&'static str> {
    let object = state.objects.try_get(id)?;
    if object.v4.face_down_v1.is_some() {
        return None;
    }
    let definition = CARD_DEFS.get(object.card_def as usize)?;
    (object.zone == Zone::Battlefield && definition.is_executable()).then_some(definition.name)
}

fn total_counters(state: &GameState, id: ObjectId) -> i64 {
    let counters = state.objects.get(id).counters;
    [
        i64::from(counters.plus1_plus1),
        i64::from(counters.minus1_minus1),
        i64::from(counters.minus0_minus1),
        i64::from(counters.stun),
        i64::from(counters.lore),
        i64::from(counters.oil),
    ]
    .into_iter()
    .map(|count| count.max(0))
    .sum()
}

/// Keywords a permanent grants itself while a printed condition holds.
pub(crate) fn conditional_self_keywords(state: &GameState, id: ObjectId) -> Keywords {
    // Few permanents have such a condition, and a name is cheap to ask. The
    // abilities still come before any condition: a permanent that lost them
    // reads none.
    if !permanent_definition_name(state, id).is_some_and(|name| {
        matches!(
            name,
            "Djeru and Hazoret"
                | "Razorkin Needlehead"
                | "Essence Channeler"
                | "Teething Wurmlet"
                | "Warden of the Inner Sky"
        )
    }) {
        return Keywords::NONE;
    }
    let Some(name) = battlefield_definition_name(state, id) else {
        return Keywords::NONE;
    };
    let controller = state.objects.get(id).controller;
    match name {
        "Djeru and Hazoret" if state.players[controller.index()].hand.len() <= 1 => {
            Keywords(Keywords::VIGILANCE.0 | Keywords::HASTE.0)
        }
        // "This creature has first strike during your turn."
        "Razorkin Needlehead" if state.active_player == controller => Keywords::FIRST_STRIKE,
        "Essence Channeler" if state.player_lost_life_this_turn_v1(controller) => {
            Keywords(Keywords::FLYING.0 | Keywords::VIGILANCE.0)
        }
        "Teething Wurmlet"
            if state
                .objects
                .iter()
                .filter(|(object_id, object)| {
                    object.zone == Zone::Battlefield
                        && object.controller == controller
                        && crate::engine::object_has_type(state, *object_id, CardType::Artifact)
                })
                .count()
                >= 3 =>
        {
            Keywords::DEATHTOUCH
        }
        // "As long as this creature has three or more counters on it, it has
        // flying and vigilance."
        "Warden of the Inner Sky" if total_counters(state, id) >= 3 => {
            Keywords(Keywords::FLYING.0 | Keywords::VIGILANCE.0)
        }
        _ => Keywords::NONE,
    }
}

/// Counters a permanent enters with beyond `CardDef::enters_with_plus_one_counters`,
/// applied in the same entry step before triggers and state-based actions.
pub(crate) fn apply_conditional_entry_counters(
    state: &mut GameState,
    id: ObjectId,
    input: Option<&crate::doubling_season_v48::ReplacementInputV48>,
) {
    let Some(name) = battlefield_definition_name(state, id) else {
        return;
    };
    let controller = state.objects.get(id).controller;
    // Do not quote an unrequested counter for every ordinary entry.
    let requested = match name {
        "Ascendant Packleader" => {
            if crate::doubling_season_v48::requires_successor(state)
                || input.is_some_and(|input| !input.seasons.is_empty())
            {
                input
                    .and_then(|input| input.entry_controls_big)
                    .unwrap_or_else(|| {
                        state.players[controller.index()]
                            .battlefield
                            .iter()
                            .any(|other| {
                                *other != id && crate::engine::object_mana_value(state, *other) >= 4
                            })
                    })
            } else {
                state.players[controller.index()]
                    .battlefield
                    .iter()
                    .any(|other| {
                        *other != id && crate::engine::object_mana_value(state, *other) >= 4
                    })
            }
        }
        "Evolving Adaptive" => true,
        _ => false,
    };
    if !requested {
        return;
    }
    let count = match crate::doubling_season_v48::entry_amount(state, input, controller, 1) {
        Ok(count) => count,
        Err(_) => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                id,
            ));
            return;
        }
    };
    let checked = crate::doubling_season_v48::requires_successor(state)
        || input.is_some_and(|input| !input.seasons.is_empty());
    match name {
        "Ascendant Packleader" => {
            if checked {
                let Some(total) = state
                    .objects
                    .get(id)
                    .counters
                    .plus1_plus1
                    .checked_add(count)
                else {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        id,
                    ));
                    return;
                };
                state.objects.get_mut(id).counters.plus1_plus1 = total;
            } else {
                state.objects.get_mut(id).counters.plus1_plus1 += count;
            }
        }
        "Evolving Adaptive" => {
            if checked {
                let total = i16::try_from(count)
                    .ok()
                    .and_then(|count| state.objects.get(id).counters.oil.checked_add(count));
                let Some(total) = total else {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        id,
                    ));
                    return;
                };
                state.objects.get_mut(id).counters.oil = total;
            } else {
                state.objects.get_mut(id).counters.oil += i16::try_from(count).unwrap_or(i16::MAX);
            }
        }
        _ => unreachable!("only actual requested conditional counter families reach commit"),
    }
}

/// Power/toughness a permanent's own static gives itself from its counters.
pub(crate) fn self_counter_boost(state: &GameState, id: ObjectId) -> (i32, i32) {
    match permanent_definition_name(state, id) {
        // "This creature gets +1/+1 for each oil counter on it."
        Some("Evolving Adaptive")
            if crate::continuous_characteristics_v1::printed_abilities_active(state, id) =>
        {
            let oil = i32::from(state.objects.get(id).counters.oil);
            (oil, oil)
        }
        _ => (0, 0),
    }
}

/// Definitions whose leave-the-battlefield abilities read the counters the
/// permanent had (`GameState::counter_lki_v1`).
pub(crate) fn reads_counter_lki(card_def: u16) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w03_v1::reads_counter_lki(card_def) {
        return true;
    }
    matches!(
        CARD_DEFS.get(card_def as usize).map(|def| def.name),
        Some(
            "Quirion Beastcaller"
                | "Unstoppable Slasher"
                | "Essence Channeler"
                // Eternal catalog: Blast Zone reads its charge counters
                // after it is sacrificed.
                | "Blast Zone"
        )
    ) || (cfg!(feature = "eternal-fixtures")
        && CARD_DEFS.get(card_def as usize).is_some_and(|def| {
            crate::eternal_legacy_e8a_v1::statics::reads_counter_lki(def.name)
                || crate::eternal_cube_c7c_v1::reads_counter_lki(def.name)
        }))
}

/// Generic ward costs other permanents grant `id`, one entry per granting
/// permanent: "Each other Human you control ... has ward {1}" (Coppercoat
/// Vanguard).
pub(crate) fn granted_ward_generics(state: &GameState, id: ObjectId) -> Vec<u8> {
    let Some(object) = state.objects.try_get(id) else {
        return Vec::new();
    };
    if object.zone != Zone::Battlefield
        || !crate::engine::object_has_type(state, id, CardType::Creature)
        || !crate::engine::has_effective_subtype(state, id, Subtype::Human)
    {
        return Vec::new();
    }
    state.players[object.controller.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&source| {
            source != id
                && battlefield_definition_name(state, source) == Some("Coppercoat Vanguard")
        })
        .map(|_| 1)
        .collect()
}

/// Whether a ward trigger costing `generic` on a permanent of `card_def` can
/// come from a grant above. The grant may have ended by the time the trigger
/// is validated on the stack, so this checks only the printed shape.
pub(crate) fn may_have_granted_ward(card_def: u16, generic: u8) -> bool {
    generic == 1
        && CARD_DEFS.get(card_def as usize).is_some_and(|def| {
            def.has_type(CardType::Creature) && def.subtypes.contains(&Subtype::Human)
        })
}

/// A characteristic-defining ability setting the card's own power (604.3),
/// applied in every zone. Effects that set power and toughness outright
/// (`continuous_characteristics_v1::creature_override`) still win.
pub(crate) fn characteristic_defining_power(state: &GameState, id: ObjectId) -> Option<i32> {
    let object = state.objects.try_get(id)?;
    let definition = CARD_DEFS.get(object.card_def as usize)?;
    if !definition.is_executable()
        || (object.zone == Zone::Battlefield
            && !crate::continuous_characteristics_v1::printed_abilities_active(state, id))
    {
        return None;
    }
    let controller = object.controller;
    let count = match definition.name {
        "Regal Bunnicorn" => state.players[controller.index()]
            .battlefield
            .iter()
            .filter(|&&permanent| !crate::engine::object_has_type(state, permanent, CardType::Land))
            .count(),
        // "Adeline's power is equal to the number of creatures you control."
        "Adeline, Resplendent Cathar" => state.players[controller.index()]
            .battlefield
            .iter()
            .filter(|&&creature| {
                crate::engine::object_has_type(state, creature, CardType::Creature)
            })
            .count(),
        // "Haughty Djinn's power is equal to the number of instant and
        // sorcery cards in your graveyard."
        "Haughty Djinn" => state.players[controller.index()]
            .graveyard
            .iter()
            .filter(|&&card| {
                let card = state.objects.get(card);
                let def = &CARD_DEFS[card.card_def as usize];
                card.spell_copy_origin.is_none()
                    && (def.has_type(CardType::Instant) || def.has_type(CardType::Sorcery))
            })
            .count(),
        #[cfg(feature = "eternal-fixtures")]
        _ => return crate::eternal_cards_v1::characteristic_defining_power(state, id),
        #[cfg(not(feature = "eternal-fixtures"))]
        _ => return None,
    };
    Some(i32::try_from(count).unwrap_or(i32::MAX))
}

pub(crate) fn characteristic_defining_toughness(state: &GameState, id: ObjectId) -> Option<i32> {
    let object = state.objects.try_get(id)?;
    if CARD_DEFS.get(object.card_def as usize)?.name == "Regal Bunnicorn" {
        characteristic_defining_power(state, id)
    } else {
        #[cfg(feature = "eternal-fixtures")]
        {
            crate::eternal_cards_v1::characteristic_defining_toughness(state, id)
        }
        #[cfg(not(feature = "eternal-fixtures"))]
        {
            None
        }
    }
}

/// Life `player` actually loses when they would lose `amount` (from damage,
/// an effect, or a life payment): "If an opponent would lose life during
/// your turn, they lose twice that much life instead" (Bloodletter of
/// Aclazotz), once per Bloodletter the active player controls.
pub(crate) fn modified_life_loss(
    state: &GameState,
    player: crate::ids::PlayerId,
    amount: i32,
) -> i32 {
    let active = state.active_player;
    if amount <= 0 || player == active {
        return amount;
    }
    state.players[active.index()]
        .battlefield
        .iter()
        .filter(|&&source| {
            battlefield_definition_name(state, source) == Some("Bloodletter of Aclazotz")
                && state.objects.get(source).controller == active
        })
        .fold(amount, |lost, _| lost.saturating_mul(2))
}

/// Active Bloodletter of Aclazotz battlefield links controlled by the active
/// player that double `player`'s life loss right now (CR 118.11), sorted and
/// deduplicated for deterministic recording on `CastLifeXPaidV1`.
pub(crate) fn active_bloodletter_links(
    state: &GameState,
    player: crate::ids::PlayerId,
) -> Vec<crate::state::ObjectLinkV4> {
    let active = state.active_player;
    if player == active {
        return Vec::new();
    }
    let mut links: Vec<crate::state::ObjectLinkV4> = state.players[active.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&source| {
            battlefield_definition_name(state, source) == Some("Bloodletter of Aclazotz")
                && state.objects.get(source).controller == active
        })
        .map(|object| crate::state::ObjectLinkV4 {
            object,
            zone_change_count: state.objects.get(object).zone_change_count,
        })
        .collect();
    links.sort_by_key(|link| (link.object.0, link.zone_change_count));
    links.dedup();
    links
}

/// Exact quote for new unbounded soul-count loss. Legacy callers retain
/// their existing saturating calculation; this path refuses an inexact quote.
pub(crate) fn modified_soul_life_loss_checked_v1(
    state: &GameState,
    player: crate::ids::PlayerId,
    amount: i32,
) -> Result<i32, String> {
    let active = state.active_player;
    if amount <= 0 || player == active {
        return Ok(amount);
    }
    state.players[active.index()]
        .battlefield
        .iter()
        .filter(|&&source| {
            battlefield_definition_name(state, source) == Some("Bloodletter of Aclazotz")
                && state.objects.get(source).controller == active
        })
        .try_fold(amount, |lost, _| {
            lost.checked_mul(2)
                .ok_or_else(|| "soul life-loss modifier overflow".into())
        })
}

/// Generic mana a spell with `types` cast by `caster` costs more and less
/// because of permanents' statics: "Noncreature spells cost {1} more to
/// cast" (Thalia, Guardian of Thraben, any controller) and "Instant and
/// sorcery spells you cast cost {1} less to cast" (Haughty Djinn).
pub(crate) fn spell_cost_generic_modifiers(
    state: &GameState,
    types: &[CardType],
    caster: crate::ids::PlayerId,
) -> (u8, u8) {
    if crate::continuous_source_frame_v1::absent(state, "Thalia, Guardian of Thraben")
        && crate::continuous_source_frame_v1::absent(state, "Haughty Djinn")
    {
        return (0, 0);
    }
    let mut increase = 0u8;
    let mut reduction = 0u8;
    for seat in &state.players {
        for &source in &seat.battlefield {
            match battlefield_definition_name(state, source) {
                Some("Thalia, Guardian of Thraben") if !types.contains(&CardType::Creature) => {
                    increase = increase.saturating_add(1)
                }
                Some("Haughty Djinn")
                    if state.objects.get(source).controller == caster
                        && (types.contains(&CardType::Instant)
                            || types.contains(&CardType::Sorcery)) =>
                {
                    reduction = reduction.saturating_add(1)
                }
                _ => {}
            }
        }
    }
    (increase, reduction)
}

/// Printed "activate only if" conditions beyond timing and per-turn limits.
pub(crate) fn activation_condition_met(
    state: &GameState,
    source: ObjectId,
    ability_index: usize,
) -> bool {
    match (battlefield_definition_name(state, source), ability_index) {
        // "Activate only if an opponent has lost life this turn and only
        // once each turn."
        (Some("Hired Claw"), 0) => {
            let controller = state.objects.get(source).controller;
            state.player_lost_life_this_turn_v1(controller.opponent())
        }
        _ => true,
    }
}

fn link_is_live_on_battlefield(state: &GameState, link: crate::state::ObjectLinkV4) -> bool {
    state.objects.try_get(link.object).is_some_and(|object| {
        object.zone == Zone::Battlefield && object.zone_change_count == link.zone_change_count
    })
}

fn restriction_active(
    state: &GameState,
    restriction: &crate::state::AttackBlockRestrictionV1,
) -> bool {
    link_is_live_on_battlefield(state, restriction.creature)
        && link_is_live_on_battlefield(state, restriction.source)
        && state.objects.get(restriction.source.object).controller == restriction.controller
}

/// A "for as long as" duration ends permanently the first time its
/// condition becomes false, even if control returns later (CR 611.2b).
pub(crate) fn expire_attack_block_restrictions(state: &mut GameState) {
    let mut restrictions = state
        .attack_block_restrictions_v1
        .take()
        .unwrap_or_default();
    restrictions.retain(|restriction| restriction_active(state, restriction));
    state.attack_block_restrictions_v1 = (!restrictions.is_empty()).then_some(restrictions);
}

pub(crate) use crate::creature_stats_lki_v1::current_or_last_creature_stats;
#[cfg(any(
    feature = "limited-fdn-fixtures",
    feature = "standard-magezero-fixtures"
))]
pub(crate) use crate::creature_stats_lki_v1::record_creature_stats_lki;

/// Whether a recorded restriction stops `id` from attacking or blocking.
pub(crate) fn cant_attack_or_block(state: &GameState, id: ObjectId) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w03_v1::cant_attack_or_block(state, id) {
        return true;
    }
    state
        .attack_block_restrictions_v1
        .as_ref()
        .is_some_and(|restrictions| {
            restrictions.iter().any(|restriction| {
                restriction.creature.object == id && restriction_active(state, restriction)
            })
        })
}

/// Records a restriction, dropping any whose duration has already ended.
pub(crate) fn record_attack_block_restriction(
    state: &mut GameState,
    restriction: crate::state::AttackBlockRestrictionV1,
) {
    let mut restrictions = state
        .attack_block_restrictions_v1
        .take()
        .unwrap_or_default();
    restrictions.retain(|existing| restriction_active(state, existing));
    if restriction_active(state, &restriction) {
        restrictions.push(restriction);
    }
    state.attack_block_restrictions_v1 = (!restrictions.is_empty()).then_some(restrictions);
}

/// One static ability above, as the rules-vector extractor describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StandardStaticV1 {
    /// The permanent has these keywords while a printed condition holds.
    ConditionalSelfKeywords(Keywords),
    /// Enters with a +1/+1 counter if its controller controls another
    /// permanent with mana value 4 or greater.
    EntersWithPlusOneCounterIfControlsManaValueFour,
    /// Enters with an oil counter.
    EntersWithOilCounter,
    /// Gets +1/+1 for each oil counter on it.
    PlusOnePerOilCounter,
    /// Each other Human its controller controls has ward {1}.
    GrantsWardToOtherHumans,
    /// Power equals the number of creatures its controller controls.
    PowerEqualsControlledCreatures,
    /// Power and toughness equal controlled nonland permanents.
    PowerToughnessEqualsControlledNonlandPermanents,
    /// Power equals the number of instant and sorcery cards in its
    /// controller's graveyard.
    PowerEqualsGraveyardInstantsAndSorceries,
    /// An opponent's life loss during its controller's turn doubles.
    DoublesOpponentLifeLossOnYourTurn,
    /// Noncreature spells cost {1} more.
    NoncreatureSpellsCostOneMore,
    /// Its controller's instant and sorcery spells cost {1} less.
    YourInstantsAndSorceriesCostOneLess,
    /// Its first activated ability needs an opponent to have lost life this
    /// turn, once per turn.
    FirstAbilityNeedsOpponentLifeLossThisTurn,
}

/// The statics this module applies for the definition named `name`. Every
/// name keyed above except the counter last-known-information bookkeeping
/// (`reads_counter_lki`) has an entry.
pub(crate) fn rules_vector_statics(name: &str) -> &'static [StandardStaticV1] {
    match name {
        "Teething Wurmlet" => &[StandardStaticV1::ConditionalSelfKeywords(
            Keywords::DEATHTOUCH,
        )],
        "Essence Channeler" => &[StandardStaticV1::ConditionalSelfKeywords(Keywords(
            Keywords::FLYING.0 | Keywords::VIGILANCE.0,
        ))],
        "Razorkin Needlehead" => &[StandardStaticV1::ConditionalSelfKeywords(
            Keywords::FIRST_STRIKE,
        )],
        "Warden of the Inner Sky" => &[StandardStaticV1::ConditionalSelfKeywords(Keywords(
            Keywords::FLYING.0 | Keywords::VIGILANCE.0,
        ))],
        "Ascendant Packleader" => {
            &[StandardStaticV1::EntersWithPlusOneCounterIfControlsManaValueFour]
        }
        "Evolving Adaptive" => &[
            StandardStaticV1::EntersWithOilCounter,
            StandardStaticV1::PlusOnePerOilCounter,
        ],
        "Coppercoat Vanguard" => &[StandardStaticV1::GrantsWardToOtherHumans],
        "Adeline, Resplendent Cathar" => &[StandardStaticV1::PowerEqualsControlledCreatures],
        "Regal Bunnicorn" => &[StandardStaticV1::PowerToughnessEqualsControlledNonlandPermanents],
        "Haughty Djinn" => &[
            StandardStaticV1::PowerEqualsGraveyardInstantsAndSorceries,
            StandardStaticV1::YourInstantsAndSorceriesCostOneLess,
        ],
        "Bloodletter of Aclazotz" => &[StandardStaticV1::DoublesOpponentLifeLossOnYourTurn],
        "Thalia, Guardian of Thraben" => &[StandardStaticV1::NoncreatureSpellsCostOneMore],
        "Hired Claw" => &[StandardStaticV1::FirstAbilityNeedsOpponentLifeLossThisTurn],
        _ => &[],
    }
}
