//! Static abilities and engine hooks of the wave E8a cards: Harbinger of
//! the Seas' land type change, Back to Basics' untap prohibition, Teferi,
//! Time Raveler's timing rules, Dark Matter Manipulator's, Wight of the
//! Reliquary's and Lion Sash's power, Lion Sash's reconfigure, Wishclaw
//! Talisman's wish counters, Valgavoth's Lair's chosen color, Rain of
//! Filth's granted mana ability, Hogaak's graveyard cast and Skyclave
//! Apparition's Illusion tokens.

use super::{
    active_named, active_permanents, definition, definition_name, e8a_state, link_live_in,
    live_link, read_state, TurnV1, AETHER_VIAL, BACK_TO_BASICS, DARK_MATTER_MANIPULATOR,
    HARBINGER_OF_THE_SEAS, HOGAAK, ILLUSION_TOKEN, LION_SASH, RAIN_OF_FILTH, TEFERI,
    VALGAVOTHS_LAIR, WIGHT_OF_THE_RELIQUARY, WISHCLAW_TALISMAN,
};
use crate::card_def::{CardType, Subtype, Supertype, CARD_DEFS};
use crate::event::{self, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::state::{GameState, ObjectLinkV4, Zone};

/// The land types a nonbasic land loses under Harbinger of the Seas.
pub(crate) const LAND_TYPES: [Subtype; 18] = [
    Subtype::Plains,
    Subtype::Island,
    Subtype::Swamp,
    Subtype::Mountain,
    Subtype::Forest,
    Subtype::Desert,
    Subtype::Gate,
    Subtype::Cave,
    Subtype::Urzas,
    Subtype::Tower,
    Subtype::PowerPlant,
    Subtype::Mine,
    Subtype::Lair,
    Subtype::Locus,
    Subtype::Sphere,
    Subtype::Town,
    Subtype::Cloud,
    Subtype::Planet,
];

const COLORS: [ManaColor; 5] = [
    ManaColor::W,
    ManaColor::U,
    ManaColor::B,
    ManaColor::R,
    ManaColor::G,
];

/// Whether `object` is a nonbasic land on the battlefield, read from its
/// printed face. It can have stopped being a land. `keeps_set_land_type` asks
/// that for a set land type. Back to Basics doesn't ask it yet (#1451).
fn nonbasic_land(state: &GameState, object: ObjectId) -> bool {
    state.objects.try_get(object).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && live.v4.face_down_v1.is_none()
            && CARD_DEFS
                .get(usize::from(live.card_def))
                .is_some_and(|def| {
                    def.types_for_face(live.v4.face_index)
                        .contains(&CardType::Land)
                        && !def.supertypes.contains(&Supertype::Basic)
                })
    })
}

// ---- Back to Basics -------------------------------------------------------------------

/// Back to Basics: "Nonbasic lands don't untap during their controllers'
/// untap steps."
pub(crate) fn prevents_untap_step(state: &GameState, object: ObjectId) -> bool {
    nonbasic_land(state, object)
        && active_permanents(state, BACK_TO_BASICS, None)
            .next()
            .is_some()
}

// ---- Harbinger of the Seas ------------------------------------------------------------

/// A recorded Moon or Harbinger sets types in layer 4, before it can lose
/// abilities in layer 6 (613.1d, 613.1f, 613.6). A face-down permanent
/// already lacks that text in layer 1.
pub(crate) fn land_type_source_name(state: &GameState, link: ObjectLinkV4) -> Option<&'static str> {
    if !link_live_in(state, link, Zone::Battlefield) {
        return None;
    }
    let live = state.objects.get(link.object);
    let def = CARD_DEFS.get(usize::from(live.card_def))?;
    (live.v4.face_index == 0 && live.v4.face_down_v1.is_none() && def.is_executable())
        .then_some(def.name)
}

/// The timestamp of the latest Harbinger of the Seas whose ability applies,
/// if `object` is a nonbasic land it makes an Island.
fn harbinger_timestamp(state: &GameState, object: ObjectId) -> Option<u64> {
    let e8a = read_state(state)?;
    if e8a.harbingers.is_empty() || !nonbasic_land(state, object) {
        return None;
    }
    e8a.harbingers
        .iter()
        .filter(|(link, _)| land_type_source_name(state, *link) == Some(HARBINGER_OF_THE_SEAS))
        .map(|(_, timestamp)| *timestamp)
        .max()
}

/// The land type a nonbasic land has under Harbinger of the Seas
/// ("Nonbasic lands are Islands.") or wave E9a's Blood Moon and Magus of the
/// Moon ("Nonbasic lands are Mountains."), the later effect winning
/// (613.7), with that effect's timestamp and the color of the mana ability
/// it gives. Vision Charm, Spreading Seas and Multiversal Passage set land
/// types too.
fn latest_land_type_setter(
    state: &GameState,
    object: ObjectId,
) -> Option<(u64, Subtype, ManaColor)> {
    let islands = harbinger_timestamp(state, object)
        .map(|timestamp| (timestamp, Subtype::Island, ManaColor::U));
    let mountains = crate::eternal_legacy_e9a_v1::statics::moon_timestamp(state, object)
        .map(|timestamp| (timestamp, Subtype::Mountain, ManaColor::R));
    // Vision Charm's chosen basic land type (wave P1a).
    let charmed = crate::eternal_premodern_p1a_v1::statics::land_type_setter(state, object);
    // Spreading Seas (wave S1d): "Enchanted land is an Island."
    let seas = crate::eternal_sideboard_s1d_v1::statics::island_aura_timestamp(state, object)
        .map(|timestamp| (timestamp, Subtype::Island, ManaColor::U));
    // Multiversal Passage (Vintage Cube wave C2a): "This land is the chosen
    // type."
    let passage = crate::eternal_cube_c2a_v1::land_type_setter(state, object);
    [islands, mountains, charmed, seas, passage]
        .into_iter()
        .flatten()
        .max_by_key(|(timestamp, _, _)| *timestamp)
}

/// Whether `object` has the type that `latest_land_type_setter` sets. A land card
/// that stopped being a land has no land type to set (205.3d). It drops the
/// setter only if it gets no printed ability back with that, see
/// `regains_no_ability`. By the rules any other one should drop it too and have
/// its abilities. It doesn't yet: Valgavoth's Lair would then ask for its color
/// long after it entered (614.12a), and Urborg would add Swamps.
///
/// A permanent that shows a nonland card now can still have the type of
/// Vision Charm or Passage from when it was a land. It should lose that too
/// and have its abilities. It doesn't yet: as a copy of Agatha's Soul Cauldron
/// it could then use cards that an earlier Cauldron copy of the same permanent
/// exiled (607.5).
fn keeps_set_land_type(state: &GameState, object: ObjectId) -> bool {
    shows_nonland_card(state, object)
        || !regains_no_ability(state, object)
        || crate::engine::object_has_type(state, object, CardType::Land)
}

/// The latest land type setter, unless `object` drops it.
fn land_type_setter(state: &GameState, object: ObjectId) -> Option<(u64, Subtype, ManaColor)> {
    latest_land_type_setter(state, object).filter(|_| keeps_set_land_type(state, object))
}

/// Whether `object` drops the land type that an effect would set. It then has no
/// printed ability on the battlefield: Oko or an Aura took them all, or it could only
/// use the mana of its own land types and lost that with them, see
/// `regains_no_ability`.
///
/// Only `event` asks this, for the record that a permanent left without its printed
/// abilities. That record is true for such a permanent, and it stands where it always
/// did. An older Ultima is played again with it and has to come out the same.
pub(crate) fn drops_land_type_setter(state: &GameState, object: ObjectId) -> bool {
    latest_land_type_setter(state, object).is_some() && !keeps_set_land_type(state, object)
}

/// Whether `object` would have no printed ability without a land type setter
/// either. Oko or Witness Protection took them all. Or it is a card with a basic
/// land type, or Multiversal Passage, and all it could use now is the mana of its
/// land types, which goes with them while it is no land
/// (`standard_cards_v1::mana_abilities_active`).
///
/// The type alone doesn't prove that. A copy can have more than the card it
/// shows, for example the sacrifice of a Phantasmal Image or a Thespian's Stage's
/// own ability. And Theorist's Sanctum, an Island, has another activated ability.
/// Those keep the setter. What else the other cards say matters only as they
/// enter or in the hand; a test lists them.
fn regains_no_ability(state: &GameState, object: ObjectId) -> bool {
    lost_all_abilities(state, object)
        || (shows_its_own_front(state, object)
            && definition(state, object).is_some_and(|def| {
                (def.name == crate::eternal_cube_c2a_v1::MULTIVERSAL_PASSAGE
                    || crate::standard_cards_v1::has_basic_land_type(def))
                    && def
                        .activated_abilities
                        .iter()
                        .all(|ability| ability.activation_zone != Zone::Battlefield)
            }))
}

/// Whether Oko made `object` an Elk or an Aura such as Witness Protection took its
/// abilities, whatever card it is.
fn lost_all_abilities(state: &GameState, object: ObjectId) -> bool {
    crate::eternal_e5a_v1::statics::elk_timestamp(state, object).is_some()
        || crate::continuous_characteristics_v1::creature_override(state, object)
            .is_some_and(|(characteristics, _)| characteristics.loses_abilities)
}

/// Whether `object` is a card that shows its own front face: not face down, no
/// token and no copy, whether it entered as one or became one.
pub(crate) fn shows_its_own_front(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .is_some_and(|live| live.v4.face_down_v1.is_none() && live.v4.face_index == 0)
        && !may_be_another_card(state, object)
}

/// Whether `object` can be another card than the one it shows: a copy, a token, or a
/// permanent that was a copy. In a new game each of them shows the right card. But an
/// older save has no order for two copies on one permanent (`copy_order_v1`). There it
/// can show the wrong card while one of them still runs or after both, and so can a
/// later copy of it (#1211). Nothing marks such a copy. So the rules for land cards
/// that are no lands (#1519) don't count for any of these yet.
fn may_be_another_card(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .is_some_and(|live| live.v4.is_token)
        || crate::standard_cards_v1::is_a_copy(state, object)
        || crate::standard_cards_v1::copies_leave_its_card_open(state, object)
}

/// Whether the card that `object` is now, copies included, is no land.
fn shows_nonland_card(state: &GameState, object: ObjectId) -> bool {
    definition(state, object).is_some_and(|def| {
        !def.types_for_face(state.objects.get(object).v4.face_index)
            .contains(&CardType::Land)
    })
}

/// Whether effects can add land types to `object`: it is a land now (205.3d). A
/// land that Swift Reconfiguration made a Vehicle is none. But while such a
/// Vehicle keeps a set land type, see `land_type_setter`, it keeps added ones as
/// well: they can be all the mana it has of a color. The same goes for one that can
/// be another card, unless that card has no abilities now either.
pub(crate) fn takes_land_types(state: &GameState, object: ObjectId) -> bool {
    crate::engine::object_has_type(state, object, CardType::Land)
        || (!shows_nonland_card(state, object)
            && (land_type_setter(state, object).is_some()
                || (may_be_another_card(state, object) && !lost_all_abilities(state, object))))
}

/// Whether `object` keeps the types that Navigator's Compass gave it as a land. A
/// permanent that can be another card also keeps them if it shows a nonland card by
/// now, unless it has no abilities. Saheeli makes a copy of Myr Enforcer a Dryad
/// Arbor, for example. When the first copy ends in an older save without the order of
/// the two, the game shows the permanent's own card, although it still is that Arbor
/// (#1211). In a new game it stays the Arbor. There this only leaves the type on a
/// permanent whose copy of a land has ended, as on `main`; by the rules it has none
/// then (205.3d). Urborg and Yavimaya don't need this, because they only look for a
/// land card.
pub(crate) fn keeps_compass_types(state: &GameState, object: ObjectId) -> bool {
    takes_land_types(state, object)
        || (may_be_another_card(state, object) && !lost_all_abilities(state, object))
}

/// Harbinger of the Seas and the moons (305.7: such a land loses its land
/// types and all abilities from its rules text and has "{T}: Add {U}." or
/// "{T}: Add {R}.") The removal's timestamp for a nonbasic land. Alpine
/// Moon's (wave S1g) removes all abilities of the lands it names at its own
/// timestamp; the later removal applies.
pub(crate) fn removal_timestamp(state: &GameState, object: ObjectId) -> Option<u64> {
    land_type_setter(state, object)
        .map(|(timestamp, _, _)| timestamp)
        .max(crate::eternal_sideboard_s1g_v1::alpine_timestamp(
            state, object,
        ))
}

/// The removal above that also removes abilities other effects granted
/// `object` earlier (613.7): Alpine Moon's, which says "lose all land types
/// and abilities". Harbinger of the Seas and the moons set a basic land type,
/// and under 305.7 that does not remove abilities granted by other effects.
pub(crate) fn granted_ability_removal_timestamp(
    state: &GameState,
    object: ObjectId,
) -> Option<u64> {
    crate::eternal_sideboard_s1g_v1::alpine_timestamp(state, object)
}

/// Harbinger of the Seas and the moons: a nonbasic land's land types become
/// Island or Mountain. Other subtypes (Dryad Arbor's Dryad) stay. Alpine
/// Moon (wave S1g) removes the land types of the lands it names, and a
/// setter with a later timestamp sets one again (613.7). A land type added
/// "in addition to its other land types" by an effect later than both
/// (Yavimaya, Cradle of Growth; Urborg, Tomb of Yawgmoth; Navigator's
/// Compass) is added again; an earlier one stays removed.
///
/// A permanent that drops its setter because it is no land has no land type at
/// all. Kellan, Planar Trailblazer's ability can leave it the printed ones, and
/// the setter still takes those. Nothing adds one to it, see `takes_land_types`.
pub(crate) fn adjust_subtypes(state: &GameState, object: ObjectId, subtype_ids: &mut Vec<u16>) {
    let latest = latest_land_type_setter(state, object);
    let setter = latest.filter(|_| keeps_set_land_type(state, object));
    let alpine = crate::eternal_sideboard_s1g_v1::alpine_timestamp(state, object);
    if latest.is_none() && alpine.is_none() {
        return;
    }
    subtype_ids.retain(|&id| LAND_TYPES.iter().all(|land| land.stable_id() != id));
    if let Some((timestamp, land_type, _)) = setter {
        if alpine.is_none_or(|moon| moon < timestamp) {
            subtype_ids.push(land_type.stable_id());
        }
    }
    let removed_at = setter
        .map(|(timestamp, _, _)| timestamp)
        .max(alpine)
        .unwrap_or(0);
    for (land_type, added_at) in additional_land_types(state, object) {
        if added_at > removed_at {
            subtype_ids.push(land_type.stable_id());
        }
    }
    subtype_ids.sort_unstable();
    subtype_ids.dedup();
}

/// The land types effects add to `object` "in addition to its other land
/// types", each with its effect's timestamp.
fn additional_land_types(state: &GameState, object: ObjectId) -> Vec<(Subtype, u64)> {
    let mut types =
        crate::eternal_sideboard_s1d_v1::statics::extra_land_type_timestamps(state, object);
    // Yavimaya's reader looks at the printed land only.
    if let Some(timestamp) = crate::eternal_legacy_e7a_v1::extra_forest_timestamp(state, object)
        .filter(|_| takes_land_types(state, object))
    {
        types.push((Subtype::Forest, timestamp));
    }
    if let Some(timestamp) =
        crate::eternal_sideboard_s1c_v1::statics::extra_swamp_timestamp(state, object)
    {
        types.push((Subtype::Swamp, timestamp));
    }
    types
}

/// Mana abilities this module grants: a nonbasic land under Harbinger of
/// the Seas has "{T}: Add {U}." (under a moon, "{T}: Add {R}."); Valgavoth's
/// Lair has "{T}: Add one mana of the chosen color." A land Alpine Moon
/// names (wave S1g) has "{T}: Add one mana of any color.", gained in layer 6
/// after every land type change, whose mana abilities its removal ends.
pub(crate) fn granted_mana_colors(state: &GameState, object: ObjectId) -> Vec<ManaColor> {
    if crate::eternal_sideboard_s1g_v1::alpine_timestamp(state, object).is_some() {
        return COLORS.to_vec();
    }
    if let Some((_, _, color)) = land_type_setter(state, object) {
        // The land keeps its type even when layer 6 takes the intrinsic tap.
        if !crate::continuous_characteristics_v1::land_type_mana_survives(state, object) {
            return Vec::new();
        }
        return vec![color];
    }
    if active_named(state, object, VALGAVOTHS_LAIR) {
        if let Some(color) = state.objects.get(object).v4.chosen_color {
            return vec![color];
        }
    }
    Vec::new()
}

// ---- Valgavoth's Lair ---------------------------------------------------------------

/// A Moon or Harbinger already in play removes the Lair's choice on
/// entry (305.7, 614.12). Its departure doesn't create a new choice.
fn lair_entered_without_abilities(state: &GameState, lair: ObjectId) -> bool {
    use crate::eternal_legacy_e9a_v1::{
        statics::entered_under_cast_suppressor, BLOOD_MOON, MAGUS_OF_THE_MOON,
    };
    [BLOOD_MOON, MAGUS_OF_THE_MOON, HARBINGER_OF_THE_SEAS]
        .into_iter()
        .filter_map(crate::card_def::card_id_by_name)
        .any(|setter| entered_under_cast_suppressor(state, lair, setter))
}

/// The Valgavoth's Lair that still owes an entry choice.
pub(crate) fn lair_needing_color(state: &GameState) -> Option<ObjectId> {
    let id = crate::card_def::card_id_by_name(VALGAVOTHS_LAIR)?;
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
        .find(|&object| {
            let live = state.objects.get(object);
            live.card_def == id
                && live.zone == Zone::Battlefield
                && live.v4.face_index == 0
                && live.v4.chosen_color.is_none()
                && crate::continuous_characteristics_v1::printed_abilities_active(state, object)
                && !lair_entered_without_abilities(state, object)
        })
}

/// "As it enters, choose a color": the pending choice, one option per
/// color in WUBRG order.
pub(crate) fn entry_choice_decision(state: &GameState) -> Option<crate::engine::Decision> {
    let lair = lair_needing_color(state)?;
    Some(crate::engine::Decision::ChooseEffectOption {
        player: state.objects.get(lair).controller,
        source: lair,
        option_count: 5,
    })
}

/// Answers the pending Valgavoth's Lair color. `Ok(false)` when none is
/// pending.
pub(crate) fn answer_entry_choice(state: &mut GameState, option: u16) -> Result<bool, String> {
    let Some(lair) = lair_needing_color(state) else {
        return Ok(false);
    };
    let color = *COLORS
        .get(usize::from(option))
        .ok_or("Valgavoth's Lair color option is out of range")?;
    state.objects.get_mut(lair).v4.chosen_color = Some(color);
    Ok(true)
}

// ---- Power and toughness ---------------------------------------------------------------

/// Dark Matter Manipulator: "This creature gets +2/+0 for every seven cards
/// in your graveyard." Wight of the Reliquary: "This creature gets +1/+1
/// for each creature card in your graveyard." Lion Sash: "Equipped creature
/// gets +1/+1 for each +1/+1 counter on this Equipment."
pub(crate) fn controlled_boost(state: &GameState, object: ObjectId) -> (i128, i128) {
    let Some(live) = state.objects.try_get(object) else {
        return (0, 0);
    };
    let controller = live.controller;
    let mut boost = (0_i128, 0_i128);
    if active_named(state, object, DARK_MATTER_MANIPULATOR) {
        let cards = crate::effect::controller_graveyard_card_count(state, controller) as i128;
        boost.0 += 2 * (cards / 7);
    }
    if active_named(state, object, WIGHT_OF_THE_RELIQUARY) {
        let creatures = state.players[controller.index()]
            .graveyard
            .iter()
            .filter(|&&card| {
                let card_live = state.objects.get(card);
                card_live.owner == controller
                    && !card_live.v4.is_token
                    && definition(state, card)
                        .is_some_and(crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def)
            })
            .count() as i128;
        boost.0 += creatures;
        boost.1 += creatures;
    }
    let host = live_link(state, object);
    for &attached in &live.attachments {
        let Some(sash) = state.objects.try_get(attached) else {
            continue;
        };
        if sash.v4.attached_to == Some(host)
            && active_named(state, attached, LION_SASH)
            && !crate::engine::object_has_type(state, attached, CardType::Creature)
            && crate::engine::has_effective_subtype(
                state,
                attached,
                crate::card_def::Subtype::Equipment,
            )
        {
            let counters = i128::from(sash.counters.plus1_plus1.max(0));
            boost.0 += counters;
            boost.1 += counters;
        }
    }
    boost
}

/// CR 702.151a: recognize the supported reconfigure keyword by its unattach
/// ability's program, including when that definition was copied.
pub(crate) fn has_reconfigure(state: &GameState, object: ObjectId) -> bool {
    crate::continuous_characteristics_v1::printed_abilities_active(state, object)
        && CARD_DEFS[usize::from(state.objects.get(object).card_def)]
            .activated_abilities
            .iter()
            .any(|ability| (ability.effect)() == super::lion_sash_unattach())
}

/// Lion Sash's reconfigure: "While attached, this isn't a creature."
pub(crate) fn has_type_override(
    state: &GameState,
    object: ObjectId,
    card_type: CardType,
) -> Option<bool> {
    if card_type != CardType::Creature {
        return None;
    }
    let live = state.objects.try_get(object)?;
    if live.zone != Zone::Battlefield || live.v4.attached_to.is_none() {
        return None;
    }
    (CARD_DEFS.get(usize::from(live.card_def))?.name == LION_SASH).then_some(false)
}

// ---- Activations ----------------------------------------------------------------------

/// The wish counters on `object`'s battlefield incarnation.
pub(crate) fn wish_counters(state: &GameState, object: ObjectId) -> u8 {
    let Some(live) = state.objects.try_get(object) else {
        return 0;
    };
    if live.zone != Zone::Battlefield {
        return 0;
    }
    let link = live_link(state, object);
    read_state(state).map_or(0, |e8a| {
        e8a.wish_counters
            .iter()
            .find(|(host, _)| *host == link)
            .map_or(0, |(_, count)| *count)
    })
}

/// Activation restrictions: Wishclaw Talisman's needs a wish counter to
/// remove and "Activate only during your turn"; Lion Sash unattaches only
/// while attached.
pub(crate) fn activation_allowed(
    state: &GameState,
    source: ObjectId,
    name: &str,
    ability_index: usize,
) -> bool {
    match (name, ability_index) {
        (WISHCLAW_TALISMAN, 0) => {
            wish_counters(state, source) > 0
                && state.active_player == state.objects.get(source).controller
        }
        (LION_SASH, 2) => state.objects.get(source).v4.attached_to.is_some(),
        // Rain of Filth's granted ability is offered only on lands.
        (RAIN_OF_FILTH, _) => false,
        _ => true,
    }
}

/// Costs paid as an ability is put on the stack: Wishclaw Talisman's
/// "Remove a wish counter from this artifact".
pub(crate) fn activation_paid(state: &mut GameState, source: ObjectId, ability_index: u8) {
    if ability_index != 0 || definition_name(state, source) != Some(WISHCLAW_TALISMAN) {
        return;
    }
    if state.objects.get(source).zone != Zone::Battlefield {
        return;
    }
    let link = live_link(state, source);
    if let Some(entry) = e8a_state(state)
        .wish_counters
        .iter_mut()
        .find(|(host, _)| *host == link)
    {
        entry.1 = entry.1.saturating_sub(1);
    }
}

/// "Enters with" counters: Wishclaw Talisman's three wish counters.
pub(crate) fn apply_entry_counters(state: &mut GameState, object: ObjectId) {
    if definition_name(state, object) != Some(WISHCLAW_TALISMAN) {
        return;
    }
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield || live.v4.face_index != 0 {
        return;
    }
    let link = live_link(state, object);
    let counters = &mut e8a_state(state).wish_counters;
    counters.retain(|(host, _)| host.object != object);
    counters.push((link, 3));
}

// ---- Teferi, Time Raveler -------------------------------------------------------------

/// Teferi, Time Raveler: "Each opponent can cast spells only any time they
/// could cast a sorcery." Whether `player` is so restricted.
pub(crate) fn sorcery_timing_only(state: &GameState, player: PlayerId) -> bool {
    active_permanents(state, TEFERI, Some(player.opponent()))
        .next()
        .is_some()
}

/// Teferi's +1: "Until your next turn, you may cast sorcery spells as
/// though they had flash."
pub(crate) fn sorceries_have_flash(state: &GameState, player: PlayerId) -> bool {
    read_state(state).is_some_and(|e8a| e8a.sorcery_flash.contains(&player))
}

// ---- Rain of Filth ----------------------------------------------------------------------

/// Whether `land` has the ability Rain of Filth granted this turn.
fn rain_granted(state: &GameState, land: ObjectId) -> bool {
    let Some(e8a) = read_state(state) else {
        return false;
    };
    if e8a.rain_lands.is_empty() {
        return false;
    }
    let now = TurnV1::now(state);
    let Some(&(link, _)) = e8a.rain_lands.iter().find(|&&(host, turn)| {
        host.object == land && turn == now && link_live_in(state, host, Zone::Battlefield)
    }) else {
        return false;
    };
    let mut stamps = e8a
        .rain_grant_timestamps
        .0
        .iter()
        .filter_map(|&(host, turn, timestamp)| (host == link && turn == now).then_some(timestamp));
    // Legacy grants predate any active removal. A current grant has one
    // timestamp from an actual resolution, strictly below the next one.
    let timestamp = match (stamps.next(), stamps.next()) {
        (None, None) => 0,
        (Some(stamp), None) if stamp < state.engine.next_effect_timestamp => stamp,
        _ => return false,
    };
    crate::continuous_characteristics_v1::granted_ability_survives(state, land, timestamp)
}

/// The ability Rain of Filth granted `land`: 'Sacrifice this land: Add
/// {B}.' It is Rain of Filth's own ability 0.
pub(crate) fn granted_rain_ability(
    state: &GameState,
    land: ObjectId,
) -> Option<crate::card_def::ActivatedAbilityDef> {
    if !rain_granted(state, land) {
        return None;
    }
    let rain = crate::card_def::card_id_by_name(RAIN_OF_FILTH)?;
    CARD_DEFS
        .get(usize::from(rain))?
        .activated_abilities
        .first()
        .copied()
}

// The two Saga actions, Crew, Lurker and turning face up use 251..=255.
// Leave the ordinary Rain index unchanged unless another ability owns it.
const RAIN_OVERLAP_INDEX: u8 = 250;

// The land is the source of the granted ability. Sacrificing it produces
// one black even if it was tapped, and causes no tap-for-mana triggers.
fn rain_payment(
    state: &GameState,
    land: ObjectId,
) -> Result<Option<crate::mana::PaymentPlan>, &'static str> {
    let ability = granted_rain_ability(state, land).ok_or("no live Rain of Filth grant")?;
    if crate::standard_cards_v1::activations_locked(state, land) {
        return Err("cannot activate the land's abilities");
    }
    crate::engine::immediate_mana_payment(
        state,
        state.objects.get(land).controller,
        land,
        ability.cost,
        Some(ManaColor::B),
    )
}

/// Reserve the retained copy and Equipment slots even when the host is
/// tapped. Paying a tap cost must not change which action sacrifices it.
pub(crate) fn rain_ability_index(state: &GameState, land: ObjectId) -> Option<u8> {
    if rain_payment(state, land).is_err() {
        return None;
    }
    let printed = definition(state, land)?.activated_abilities.len();
    if crate::eternal_legacy_e7a_v1::retained_stage_ability(state, land).is_none()
        && !crate::engine::equipment_activation_slot_reserved(state, land)
        && crate::fishing_pole_v39::granted_ability(state, land).is_none()
        && crate::eternal_vintage_e7b_v1::statics::granted_avatar_ability(state, land).is_none()
    {
        return u8::try_from(printed).ok();
    }
    // Dense Cauldron grants keep their original indices. Never give a
    // sacrifice the same action as an existing donor.
    let occupied = crate::standard_cards_v1::cauldron_granted_abilities(state, land)
        .iter()
        .any(|&(index, ..)| index == RAIN_OVERLAP_INDEX);
    (!occupied).then_some(RAIN_OVERLAP_INDEX)
}

/// Whether activating `source`'s ability `index` is Rain of Filth's granted
/// mana ability, which the engine performs without the stack.
pub(crate) fn is_special_activation(state: &GameState, source: ObjectId, index: u8) -> bool {
    rain_ability_index(state, source) == Some(index)
}

/// Claim only the offered sacrifice action. Its index can change when
/// the land becomes a copy or gains an Equipment ability.
pub(crate) fn try_rain_activation(
    state: &mut GameState,
    player: PlayerId,
    land: ObjectId,
    index: u8,
) -> Result<bool, String> {
    if !is_special_activation(state, land, index) {
        return Ok(false);
    }
    if state.objects.get(land).controller != player {
        return Err("Rain of Filth's ability is not available on that land".to_string());
    }
    if let Some(plan) = rain_payment(state, land)? {
        crate::engine::pay_plan(state, player, &plan);
        if crate::step_bound_v1::crossed_v1(state).is_err() {
            return Ok(true);
        }
    }
    if event::log_sacrifice_owned(state, land, None).is_err()
        || event::try_propose_and_commit(state, ProposedEvent::zone_change(land, Zone::Graveyard))
            .is_err()
    {
        return Ok(true);
    }
    event::propose_and_commit(state, ProposedEvent::mana_add(player, vec![ManaColor::B]));
    Ok(true)
}

// ---- Hogaak, Arisen Necropolis -----------------------------------------------------------

/// Hogaak: "You may cast this card from your graveyard." `zone_change_count`
/// is the graveyard incarnation; the permission still covers that card once
/// it moved to the stack to be cast.
pub(crate) fn hogaak_permission(
    state: &GameState,
    object: ObjectId,
    holder: PlayerId,
    zone_change_count: u32,
) -> bool {
    state.objects.try_get(object).is_some_and(|live| {
        ((live.zone == Zone::Graveyard && live.zone_change_count == zone_change_count)
            || (live.zone == Zone::Stack
                && zone_change_count.checked_add(1) == Some(live.zone_change_count)))
            && live.owner == holder
            && !live.v4.is_token
            && live.spell_copy_origin.is_none()
            && CARD_DEFS
                .get(usize::from(live.card_def))
                .is_some_and(|def| def.name == HOGAAK && def.is_executable())
    })
}

/// Hogaak: "You can't spend mana to cast this spell." Whether the card
/// named `name` is cast only by convoke and delve.
pub(crate) fn no_mana_spell(name: &str) -> bool {
    name == HOGAAK
}

// ---- Skyclave Apparition's Illusions ------------------------------------------------------

/// An Illusion token's power and toughness: the mana value of the card
/// Skyclave Apparition exiled.
pub(crate) fn characteristic_defining_power(state: &GameState, object: ObjectId) -> Option<i32> {
    let live = state.objects.try_get(object)?;
    if live.zone != Zone::Battlefield || definition_name(state, object) != Some(ILLUSION_TOKEN) {
        return None;
    }
    let link = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    Some(read_state(state).map_or(0, |e8a| {
        e8a.illusions
            .iter()
            .find(|(token, _)| *token == link)
            .map_or(0, |(_, size)| i32::from(*size))
    }))
}

// ---- Aether Vial --------------------------------------------------------------------------

/// The charge counters on Aether Vial's ability source: the live count, or
/// the count it had as it left the battlefield.
pub(crate) fn vial_charge(state: &GameState, source: crate::state::AbilitySourceContractV4) -> i32 {
    match state.objects.try_get(source.source) {
        Some(live)
            if live.zone == Zone::Battlefield
                && live.zone_change_count == source.zone_change_count =>
        {
            live.counters.charge
        }
        _ => state
            .counter_lki_for(source.source, source.zone_change_count)
            .map_or(0, |counters| counters.charge),
    }
}

/// Whether `name` is Aether Vial, whose ability reads the charge counters it
/// had as it left the battlefield.
pub(crate) fn reads_counter_lki(name: &str) -> bool {
    name == AETHER_VIAL
}

// ---- Hogaak's payment ---------------------------------------------------------------------

/// The colors a mana symbol accepts, or `None` for a symbol that only mana
/// or life can pay.
fn pip_colors(pip: crate::mana::Pip) -> Option<Vec<ManaColor>> {
    match pip {
        crate::mana::Pip::Colored(color) => Some(vec![color]),
        crate::mana::Pip::Hybrid(first, second) => Some(vec![first, second]),
        crate::mana::Pip::Phyrexian(_) | crate::mana::Pip::PhyrexianAnyColor(_) => None,
    }
}

/// Assigns each of `pips` to a distinct creature of `creatures` with one of
/// its colors, and returns the creatures used, in pip order.
fn assign_pips(
    state: &GameState,
    pips: &[Vec<ManaColor>],
    creatures: &[ObjectId],
    used: &mut [bool],
) -> Option<Vec<ObjectId>> {
    let Some((colors, rest)) = pips.split_first() else {
        return Some(Vec::new());
    };
    for (index, &creature) in creatures.iter().enumerate() {
        if used[index] {
            continue;
        }
        let mask = crate::engine::object_color_mask(state, creature);
        if !colors
            .iter()
            .any(|&color| mask & crate::card_def::mana_color_mask(color) != 0)
        {
            continue;
        }
        used[index] = true;
        if let Some(mut assigned) = assign_pips(state, rest, creatures, used) {
            assigned.insert(0, creature);
            return Some(assigned);
        }
        used[index] = false;
    }
    None
}

/// Hogaak, Arisen Necropolis: "You can't spend mana to cast this spell.
/// Convoke, delve." Pays `pips` and `generic` with untapped creatures
/// `player` controls (each pays one colored symbol of its color or one
/// generic) and, for the generic rest, cards exiled from their graveyard,
/// oldest first. `chosen` are the creatures the player chose to tap; with
/// none chosen yet, any creatures may be used (an affordability check).
/// `excluded` objects neither convoke nor delve (the spell itself). Returns
/// the creatures to tap and the graveyard cards to exile.
pub(crate) fn hogaak_payment(
    pips: &[crate::mana::Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    excluded: &[ObjectId],
    chosen: Option<&[ObjectId]>,
) -> Option<(Vec<ObjectId>, Vec<ObjectId>)> {
    let pips = pips
        .iter()
        .map(|&pip| pip_colors(pip))
        .collect::<Option<Vec<_>>>()?;
    let eligible = |object: ObjectId| {
        let live = state.objects.get(object);
        live.zone == Zone::Battlefield
            && live.controller == player
            && !live.tapped
            && !excluded.contains(&object)
            && crate::engine::object_has_type(state, object, CardType::Creature)
    };
    let creatures = match chosen {
        Some(chosen) => {
            if chosen
                .iter()
                .enumerate()
                .any(|(index, &object)| !eligible(object) || chosen[..index].contains(&object))
            {
                return None;
            }
            chosen.to_vec()
        }
        None => state.players[player.index()]
            .battlefield
            .iter()
            .copied()
            .filter(|&object| eligible(object))
            .collect(),
    };
    let mut used = vec![false; creatures.len()];
    let colored = assign_pips(state, &pips, &creatures, &mut used)?;
    let spare = creatures
        .iter()
        .zip(&used)
        .filter_map(|(&creature, &taken)| (!taken).then_some(creature))
        .collect::<Vec<_>>();
    let graveyard = state.players[player.index()]
        .graveyard
        .iter()
        .copied()
        .filter(|&card| {
            let live = state.objects.get(card);
            live.owner == player && !live.v4.is_token && !excluded.contains(&card)
        })
        .collect::<Vec<_>>();
    let generic = usize::try_from(generic).ok()?;
    let (convokers, delved) = if chosen.is_some() {
        // Every chosen creature pays: what they leave is delved.
        if spare.len() > generic {
            return None;
        }
        (spare.len(), generic - spare.len())
    } else {
        // Delve first, then tap creatures for what remains.
        let delved = generic.min(graveyard.len());
        (generic - delved, delved)
    };
    if convokers > spare.len() || delved > graveyard.len() {
        return None;
    }
    let mut tapped = colored;
    tapped.extend(spare.into_iter().take(convokers));
    Some((tapped, graveyard[..delved].to_vec()))
}
