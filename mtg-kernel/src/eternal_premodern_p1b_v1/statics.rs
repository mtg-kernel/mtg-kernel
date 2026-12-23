//! Static abilities and engine hooks of the Premodern wave P1b cards:
//! Opalescence's type and base power/toughness change, fade, treasure and
//! depletion counters, costs paid as an ability is put on the stack
//! (Attunement's return, Parallax Wave's fade counter), the Decrees'
//! cycling triggers, Sterling Grove's granted shroud, Solitary
//! Confinement's player shroud, damage prevention and skipped draw step,
//! Tsabo's Web's untap restriction, Aura of Silence's spell tax and
//! Sickening Dreams' "discard X cards".

use super::{
    active_named, definition, definition_name, link_live_in, live_link, p1b, p1b_state,
    queue_trigger, read_state, P1bOpV1, ATTUNEMENT, AURA_OF_SILENCE, DECREE_OF_JUSTICE,
    DECREE_OF_SILENCE, LEGACYS_ALLURE, OPALESCENCE, PARALLAX_WAVE, SICKENING_DREAMS,
    SOLITARY_CONFINEMENT, STERLING_GROVE, TSABOS_WEB,
};
use crate::card_def::{CardDef, CardType, Keywords, Subtype, TargetSpec};
use crate::event::{self, DamageProposed, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AbilitySourceContractV4, GameState, ObjectLinkV4, Target, Zone};

/// The definition ids of the cards whose statics the engine asks about on
/// hot paths, so those checks compare ids before names.
struct StaticIds {
    solitary_confinement: Option<u16>,
    tsabos_web: Option<u16>,
    aura_of_silence: Option<u16>,
}

fn static_ids() -> &'static StaticIds {
    static IDS: std::sync::OnceLock<StaticIds> = std::sync::OnceLock::new();
    IDS.get_or_init(|| StaticIds {
        solitary_confinement: crate::card_def::card_id_by_name(SOLITARY_CONFINEMENT),
        tsabos_web: crate::card_def::card_id_by_name(TSABOS_WEB),
        aura_of_silence: crate::card_def::card_id_by_name(AURA_OF_SILENCE),
    })
}

/// The battlefield permanents with definition `id`, named `name`, whose
/// printed abilities apply, controlled by `controller` if given. Compares
/// definition ids first.
fn active_with_id<'a>(
    state: &'a GameState,
    id: Option<u16>,
    name: &'a str,
    controller: Option<PlayerId>,
) -> impl Iterator<Item = ObjectId> + 'a {
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .filter(move |_| !crate::continuous_source_frame_v1::absent(state, name))
        .filter(move |&player| controller.is_none_or(|wanted| wanted == player))
        .flat_map(move |player| state.players[player.index()].battlefield.iter().copied())
        .filter(move |&object| {
            id.is_some_and(|id| state.objects.get(object).card_def == id)
                && active_named(state, object, name)
                && controller.is_none_or(|player| state.objects.get(object).controller == player)
        })
}

// ---- Opalescence --------------------------------------------------------------------

/// The latest timestamp of an Opalescence other than `object` whose ability
/// applies, if `object` is a non-Aura enchantment permanent it animates.
/// Opalescence: "Each other non-Aura enchantment is a creature in addition
/// to its other types and has base power and base toughness each equal to
/// its mana value."
fn opalescence_timestamp(state: &GameState, object: ObjectId) -> Option<u64> {
    let p1b = read_state(state)?;
    if p1b.opalescences.is_empty() {
        return None;
    }
    let live = state.objects.try_get(object)?;
    if live.zone != Zone::Battlefield {
        return None;
    }
    let def = definition(state, object)?;
    // Eligibility follows the layer 4 card types: a permanent that stopped
    // being an enchantment (an Elk of Oko's) is neither animated nor given
    // the layer 7b base power and toughness. Opalescence only adds
    // Creature, so this Enchantment query never reaches it again. A
    // Necromancy whose entry trigger made it an Aura is an Aura too (its
    // mark is read directly, not through the full subtype query).
    if !crate::engine::object_has_type(state, object, CardType::Enchantment)
        || def
            .subtypes_for_face(live.v4.face_index)
            .contains(&Subtype::Aura)
        || crate::eternal_cube_c5c_v1::is_necromancy_aura(state, object)
    {
        return None;
    }
    p1b.opalescences
        .iter()
        .filter(|(host, _)| {
            host.object != object
                && link_live_in(state, *host, Zone::Battlefield)
                && active_named(state, host.object, OPALESCENCE)
        })
        .map(|(_, timestamp)| *timestamp)
        .max()
}

/// Card-type changes from this module: Opalescence makes the other non-Aura
/// enchantments creatures in addition to their other types.
pub(crate) fn has_type_override(
    state: &GameState,
    object: ObjectId,
    card_type: CardType,
) -> Option<bool> {
    (card_type == CardType::Creature && opalescence_timestamp(state, object).is_some())
        .then_some(true)
}

/// Opalescence's base power and toughness, a layer 7b setting with its
/// timestamp: each equal to the enchantment's mana value.
pub(crate) fn base_power_toughness(state: &GameState, object: ObjectId) -> Option<(i16, i16, u64)> {
    let timestamp = opalescence_timestamp(state, object)?;
    let value = i16::try_from(definition(state, object)?.mana_value).unwrap_or(i16::MAX);
    Some((value, value, timestamp))
}

// ---- Counters -----------------------------------------------------------------------

fn counters_on<T: Copy + Default>(entries: &[(ObjectLinkV4, T)], link: ObjectLinkV4) -> T {
    entries
        .iter()
        .find(|(host, _)| *host == link)
        .map_or_else(T::default, |(_, count)| *count)
}

/// The fade counters on `object`'s battlefield incarnation.
pub fn fade_counters(state: &GameState, object: ObjectId) -> u8 {
    if !link_live_in(state, live_link(state, object), Zone::Battlefield) {
        return 0;
    }
    read_state(state).map_or(0, |p1b| {
        counters_on(&p1b.fade_counters, live_link(state, object))
    })
}

/// The treasure counters on `object`'s battlefield incarnation.
pub fn treasure_counters(state: &GameState, object: ObjectId) -> u16 {
    if state
        .objects
        .try_get(object)
        .is_none_or(|live| live.zone != Zone::Battlefield)
    {
        return 0;
    }
    read_state(state).map_or(0, |p1b| {
        counters_on(&p1b.treasure_counters, live_link(state, object))
    })
}

/// The depletion counters on `object`'s battlefield incarnation.
pub fn depletion_counters(state: &GameState, object: ObjectId) -> u8 {
    if state
        .objects
        .try_get(object)
        .is_none_or(|live| live.zone != Zone::Battlefield)
    {
        return 0;
    }
    read_state(state).map_or(0, |p1b| {
        counters_on(&p1b.depletion_counters, live_link(state, object))
    })
}

/// The treasure counters a Legacy's Allure incarnation has, or had as it was
/// sacrificed to activate its ability.
pub(crate) fn allure_counters_for_link(state: &GameState, allure: ObjectLinkV4) -> u16 {
    if link_live_in(state, allure, Zone::Battlefield) {
        return read_state(state).map_or(0, |p1b| counters_on(&p1b.treasure_counters, allure));
    }
    sacrificed_allure_counters(state, allure).unwrap_or(0)
}

/// The treasure counters recorded for the latest sacrificed battlefield
/// incarnation of `allure`'s object at or before `allure`, while its
/// ability is on the stack: the frozen source of that ability, however
/// often the card moved after it was sacrificed.
pub(crate) fn sacrificed_allure_counters_before(
    state: &GameState,
    allure: ObjectLinkV4,
) -> Option<u16> {
    read_state(state)?
        .sacrificed_allures
        .iter()
        .filter(|(host, _)| {
            host.object == allure.object && host.zone_change_count <= allure.zone_change_count
        })
        .max_by_key(|(host, _)| host.zone_change_count)
        .map(|(_, count)| *count)
}

/// The treasure counters the Legacy's Allure battlefield incarnation
/// `allure` had as it was sacrificed for its ability, while that ability is
/// on the stack.
pub(crate) fn sacrificed_allure_counters(state: &GameState, allure: ObjectLinkV4) -> Option<u16> {
    read_state(state)?
        .sacrificed_allures
        .iter()
        .find(|(host, _)| *host == allure)
        .map(|(_, count)| *count)
}

/// "Enters with" counters: Parallax Wave's five fade counters (fading 5).
/// Also records, as they enter, Opalescence's timestamp and the Sterling
/// Groves whose shroud grant the keyword queries read.
pub(crate) fn apply_entry_counters(state: &mut GameState, object: ObjectId) {
    let name = definition_name(state, object);
    if !matches!(name, Some(PARALLAX_WAVE | OPALESCENCE | STERLING_GROVE)) {
        return;
    }
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield || live.v4.face_index != 0 {
        return;
    }
    let link = live_link(state, object);
    match name {
        Some(PARALLAX_WAVE) => {
            let counters = &mut p1b_state(state).fade_counters;
            counters.retain(|(host, _)| host.object != object);
            counters.push((link, super::FADE_COUNTERS));
        }
        Some(OPALESCENCE) => super::record_opalescence(state, link),
        _ => super::record_sterling_grove(state, link),
    }
}

// ---- Activations --------------------------------------------------------------------

/// Activation restrictions: Parallax Wave's ability needs a fade counter to
/// remove.
pub(crate) fn activation_allowed(
    state: &GameState,
    source: ObjectId,
    name: &str,
    ability_index: usize,
) -> bool {
    match (name, ability_index) {
        (PARALLAX_WAVE, 0) => fade_counters(state, source) > 0,
        _ => true,
    }
}

/// Costs paid as an ability is put on the stack, and the triggers its
/// payment sets off: Attunement returns to its owner's hand; Parallax Wave
/// loses a fade counter; a sacrificed Legacy's Allure keeps its counters for
/// its ability; cycling a Decree triggers it ("When you cycle this card").
pub(crate) fn activation_paid(state: &mut GameState, source: ObjectId, ability_index: u8) {
    let Some(name) = definition_name(state, source) else {
        return;
    };
    let live = state.objects.get(source);
    match (name, ability_index) {
        (ATTUNEMENT, 0) if live.zone == Zone::Battlefield => {
            event::propose_and_commit(state, ProposedEvent::zone_change(source, Zone::Hand));
        }
        (PARALLAX_WAVE, 0) if live.zone == Zone::Battlefield => {
            let link = live_link(state, source);
            if let Some(entry) = p1b_state(state)
                .fade_counters
                .iter_mut()
                .find(|(host, _)| *host == link)
            {
                entry.1 = entry.1.saturating_sub(1);
            }
        }
        (LEGACYS_ALLURE, 0) => {
            // Sacrificed as the cost: its last battlefield incarnation.
            let departed = ObjectLinkV4 {
                object: source,
                zone_change_count: live.zone_change_count.saturating_sub(1),
            };
            let count =
                read_state(state).map_or(0, |p1b| counters_on(&p1b.treasure_counters, departed));
            // Kept while its ability is on the stack (`prune`).
            let sacrificed = &mut p1b_state(state).sacrificed_allures;
            sacrificed.retain(|(host, _)| *host != departed);
            sacrificed.push((departed, count));
        }
        // Cycling triggers on the cycling itself (702.29c), wherever the
        // discarded card went (Dauthi Voidwalker exiles it instead): the
        // paid cost only has to have moved it out of its owner's hand.
        (DECREE_OF_JUSTICE, 0) if live.zone != Zone::Hand => {
            let owner = live.owner;
            let contract = AbilitySourceContractV4::capture(state, source);
            queue_trigger(
                state,
                contract,
                owner,
                p1b(P1bOpV1::DecreeSoldiersOfferV1),
                None,
            );
        }
        (DECREE_OF_SILENCE, 0) if live.zone != Zone::Hand => {
            let owner = live.owner;
            let contract = AbilitySourceContractV4::capture(state, source);
            queue_trigger(
                state,
                contract,
                owner,
                super::decree_of_silence_cycled(),
                Some(TargetSpec::AnySpellOnStack),
            );
        }
        _ => crate::eternal_premodern_p3h_v1::activation_paid(state, source, ability_index),
    }
}

// ---- Keywords, shroud and damage ------------------------------------------------------

/// Sterling Grove: "Other enchantments you control have shroud." The
/// keywords this module grants `object`.
pub(crate) fn granted_keywords(state: &GameState, object: ObjectId) -> Keywords {
    // Games without a Sterling Grove answer from the recorded list alone.
    let Some(groves) = read_state(state)
        .map(|p1b| p1b.sterling_groves.as_slice())
        .filter(|groves| !groves.is_empty())
    else {
        return Keywords::NONE;
    };
    let Some(live) = state.objects.try_get(object) else {
        return Keywords::NONE;
    };
    if live.zone != Zone::Battlefield {
        return Keywords::NONE;
    }
    let controller = live.controller;
    // Each Grove's grant has its timestamp, so a later ability removal on
    // the enchantment takes the shroud away (613.7).
    let granted = groves.iter().any(|grove| {
        grove.object != object
            && link_live_in(state, *grove, Zone::Battlefield)
            && state.objects.get(grove.object).controller == controller
            && active_named(state, grove.object, STERLING_GROVE)
            && crate::continuous_characteristics_v1::granted_ability_survives(
                state,
                object,
                state
                    .objects
                    .get(grove.object)
                    .v4
                    .layer_timestamp
                    .unwrap_or(0),
            )
    });
    if granted && crate::engine::object_has_type(state, object, CardType::Enchantment) {
        Keywords::SHROUD
    } else {
        Keywords::NONE
    }
}

/// Whether `player` has shroud: Solitary Confinement's or True Believer's
/// (Premodern sideboard wave P3a) "You have shroud."
pub(crate) fn player_has_shroud(state: &GameState, player: PlayerId) -> bool {
    solitary_confinement(state, player)
        || crate::eternal_premodern_p3a_v1::statics::player_has_shroud(state, player)
}

/// Whether `player` controls a Solitary Confinement whose abilities apply.
fn solitary_confinement(state: &GameState, player: PlayerId) -> bool {
    active_with_id(
        state,
        static_ids().solitary_confinement,
        SOLITARY_CONFINEMENT,
        Some(player),
    )
    .next()
    .is_some()
}

/// Solitary Confinement: "Prevent all damage that would be dealt to you."
pub(crate) fn prevents_damage(state: &GameState, damage: &DamageProposed) -> bool {
    match damage.target {
        Target::Player(player) => solitary_confinement(state, player),
        _ => false,
    }
}

/// Solitary Confinement: "Skip your draw step."
pub(crate) fn skips_draw_step(state: &GameState, player: PlayerId) -> bool {
    solitary_confinement(state, player)
}

/// Tsabo's Web: "Each land with an activated ability that isn't a mana
/// ability doesn't untap during its controller's untap step."
pub(crate) fn prevents_untap_step(state: &GameState, object: ObjectId) -> bool {
    if active_with_id(state, static_ids().tsabos_web, TSABOS_WEB, None)
        .next()
        .is_none()
    {
        return false;
    }
    if !crate::engine::object_has_type(state, object, CardType::Land) {
        return false;
    }
    // The Web checks which abilities the land has, even when the land is
    // tapped or the controller cannot afford the cost. Stage's exception
    // to the copy effect is part of the copiable text.
    let printed = crate::continuous_characteristics_v1::printed_abilities_active(state, object);
    if printed && crate::eternal_legacy_e7a_v1::retained_stage_ability(state, object).is_some() {
        return true;
    }
    if crate::engine::has_nonmana_equipment_or_cauldron_grant(state, object) {
        return true;
    }
    let Some(def) = definition(state, object) else {
        return false;
    };
    // Chapter II stays with the host even after its copied name changes.
    if crate::eternal_vintage_v1::has_saga_construct(state, object) {
        return true;
    }
    // The Saga's sole printed slot only represents that grant.
    if def.name == crate::eternal_vintage_v1::URZAS_SAGA {
        return false;
    }
    printed
        && def
            .activated_abilities
            .iter()
            .enumerate()
            .any(|(index, ability)| {
                crate::engine::activated_ability_face_active(state, object, ability)
                    && crate::eternal_legacy_e7a_v1::printed_mana_activation(def.name, index)
                        .is_none()
            })
}

// ---- Spell costs --------------------------------------------------------------------

/// Aura of Silence: "Artifact and enchantment spells your opponents cast
/// cost {2} more to cast." The generic increase for `caster`'s spell with
/// `types`.
pub(crate) fn spell_tax(state: &GameState, types: &[CardType], caster: PlayerId) -> u32 {
    if !(types.contains(&CardType::Artifact) || types.contains(&CardType::Enchantment)) {
        return 0;
    }
    let auras = active_with_id(
        state,
        static_ids().aura_of_silence,
        AURA_OF_SILENCE,
        Some(caster.opponent()),
    )
    .count();
    u32::try_from(auras).unwrap_or(u32::MAX).saturating_mul(2)
}

/// Sickening Dreams: "As an additional cost to cast this spell, discard X
/// cards." Its X is announced like a mana X.
pub(crate) fn announces_discard_x(def: &CardDef) -> bool {
    cfg!(feature = "eternal-fixtures") && def.name == SICKENING_DREAMS
}

/// The most X Sickening Dreams may announce: the cards in its caster's hand.
pub(crate) fn discard_x_cap(
    def: &CardDef,
    spell: ObjectId,
    player: PlayerId,
    state: &GameState,
) -> Option<u8> {
    if !announces_discard_x(def) {
        return None;
    }
    let cards = state.players[player.index()]
        .hand
        .iter()
        .filter(|&&card| card != spell)
        .count();
    Some(u8::try_from(cards).unwrap_or(u8::MAX))
}

/// Sickening Dreams' additional discard: X cards, none for X = 0. `None`
/// for every other card.
pub(crate) fn additional_discard_count(def: &CardDef, x: Option<u16>) -> Option<Option<u8>> {
    announces_discard_x(def).then(|| {
        x.filter(|&x| x > 0)
            .map(|x| u8::try_from(x).unwrap_or(u8::MAX))
    })
}
