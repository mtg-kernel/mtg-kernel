//! Static abilities and engine hooks of the sideboard wave S1a cards:
//! Choke's untap restriction, Defense Grid's and Disruptor Flute's spell
//! tax, Disruptor Flute's activation prohibition, Dread of Night's
//! power/toughness modifier, the zone-change replacements of Rest in Peace,
//! Leyline of the Void and Containment Priest, and Massacre's alternative
//! cost condition.

use super::{
    active_named, battlefield, link_live_in, live_link, read_state, s1a_state, CHOKE,
    CONTAINMENT_PRIEST, DEFENSE_GRID, DISRUPTOR_FLUTE, DREAD_OF_NIGHT, LAVINIA,
    LEYLINE_OF_THE_VOID, REST_IN_PEACE,
};
use crate::card_def::{CardType, Subtype, CARD_DEFS};
use crate::event;
use crate::ids::{ObjectId, PlayerId};
use crate::state::CastMethodV4;
use crate::state::{GameState, ObjectLinkV4, Zone};

/// The definition ids of the cards whose statics the engine asks about on
/// hot paths, so those checks compare ids before names.
struct StaticIds {
    choke: Option<u16>,
    defense_grid: Option<u16>,
    dread_of_night: Option<u16>,
}

fn static_ids() -> &'static StaticIds {
    static IDS: std::sync::OnceLock<StaticIds> = std::sync::OnceLock::new();
    IDS.get_or_init(|| StaticIds {
        choke: crate::card_def::card_id_by_name(CHOKE),
        defense_grid: crate::card_def::card_id_by_name(DEFENSE_GRID),
        dread_of_night: crate::card_def::card_id_by_name(DREAD_OF_NIGHT),
    })
}

/// The battlefield permanents with definition `id`, named `name`, whose
/// printed abilities apply. Compares definition ids first.
fn active_with_id<'a>(
    state: &'a GameState,
    id: Option<u16>,
    name: &'a str,
) -> impl Iterator<Item = ObjectId> + 'a {
    battlefield(state)
        .take_while(move |_| !crate::continuous_source_frame_v1::absent(state, name))
        .filter(move |&object| {
            id.is_some_and(|id| state.objects.get(object).card_def == id)
                && active_named(state, object, name)
        })
}

// ---- Choke -------------------------------------------------------------------------

/// Choke: "Islands don't untap during their controllers' untap steps."
pub(crate) fn prevents_untap_step(state: &GameState, object: ObjectId) -> bool {
    if active_with_id(state, static_ids().choke, CHOKE)
        .next()
        .is_none()
    {
        return false;
    }
    crate::engine::object_has_type(state, object, CardType::Land)
        && crate::engine::has_effective_subtype(state, object, Subtype::Island)
}

// ---- Spell taxes -------------------------------------------------------------------

/// Defense Grid: "Each spell costs {3} more to cast except during its
/// controller's turn." The generic increase for a spell `caster` casts.
pub(crate) fn spell_tax(state: &GameState, caster: PlayerId) -> u32 {
    if caster == state.active_player {
        return 0;
    }
    let grids = active_with_id(state, static_ids().defense_grid, DEFENSE_GRID).count();
    u32::try_from(grids).unwrap_or(u32::MAX).saturating_mul(3)
}

/// The definitions whose names live Disruptor Flutes chose.
fn flute_names(state: &GameState) -> Vec<u16> {
    let Some(s1a) = read_state(state) else {
        return Vec::new();
    };
    s1a.flute_names
        .iter()
        .filter(|(flute, _)| {
            link_live_in(state, *flute, Zone::Battlefield)
                && active_named(state, flute.object, DISRUPTOR_FLUTE)
        })
        .map(|(_, named)| *named)
        .collect()
}

/// Disruptor Flute: "Spells with the chosen name cost {3} more to cast." The
/// generic increase for a spell named `name`.
pub(crate) fn flute_spell_tax(state: &GameState, name: &str) -> u32 {
    let count = flute_names(state)
        .into_iter()
        .filter(|&named| CARD_DEFS[usize::from(named)].object_name == name)
        .count();
    u32::try_from(count).unwrap_or(u32::MAX).saturating_mul(3)
}

/// Disruptor Flute: "Activated abilities of sources with the chosen name
/// can't be activated unless they're mana abilities." Whether a non-mana
/// ability of `source` may be activated.
pub(crate) fn activation_allowed(state: &GameState, source: ObjectId) -> bool {
    let names = flute_names(state);
    if names.is_empty() {
        return true;
    }
    let source_name = crate::engine::effective_name(state, source);
    !names
        .into_iter()
        .any(|named| CARD_DEFS[usize::from(named)].object_name == source_name)
}

// ---- Dread of Night ----------------------------------------------------------------

/// Dread of Night: "White creatures get -1/-1." The modifier to `object`'s
/// power and toughness (each).
pub(crate) fn pt_modifier(state: &GameState, object: ObjectId) -> i32 {
    let Some(live) = state.objects.try_get(object) else {
        return 0;
    };
    if live.zone != Zone::Battlefield
        || crate::continuous_source_frame_v1::absent(state, DREAD_OF_NIGHT)
        || crate::engine::object_color_mask(state, object)
            & crate::card_def::mana_color_mask(crate::mana::ManaColor::W)
            == 0
        || !crate::engine::object_has_type(state, object, CardType::Creature)
    {
        return 0;
    }
    let count = active_with_id(state, static_ids().dread_of_night, DREAD_OF_NIGHT).count();
    -i32::try_from(count).unwrap_or(i32::MAX / 2)
}

// ---- Zone-change replacements --------------------------------------------------------

/// Whether any live permanent named `name` is controlled by a player for
/// whom `wanted` holds.
fn any_active_controlled_by(
    state: &GameState,
    name: &str,
    wanted: impl Fn(PlayerId) -> bool,
) -> bool {
    !crate::continuous_source_frame_v1::absent(state, name)
        && battlefield(state).any(|object| {
            active_named(state, object, name) && wanted(state.objects.get(object).controller)
        })
}

/// Rest in Peace: "If a card or token would be put into a graveyard from
/// anywhere, exile it instead." Leyline of the Void: "If a card would be put
/// into an opponent's graveyard from anywhere, exile it instead." Containment
/// Priest: "If a nontoken creature would enter and it wasn't cast, exile it
/// instead." Adjusts the proposed zone change.
pub(crate) fn replace_zone_change(state: &GameState, change: &mut event::ZoneChangeProposed) {
    let Some(live) = state.objects.try_get(change.object) else {
        return;
    };
    // A spell copy is not a card and is never put anywhere.
    if live.spell_copy_origin.is_some() {
        return;
    }
    let is_token = live.v4.is_token;
    match change.to_zone {
        Zone::Graveyard => {
            #[cfg(feature = "popular-202612-fixtures")]
            if crate::popular_w08_v1::vren_replaces_death(state, change.object) {
                change.to_zone = Zone::Exile;
                return;
            }
            let owner = live.owner;
            #[cfg(feature = "popular-202612-fixtures")]
            if crate::popular_w03_v1::replaces_graveyard_entry(state, change.object) {
                change.to_zone = Zone::Exile;
                return;
            }
            if any_active_controlled_by(state, REST_IN_PEACE, |_| true)
                || (!is_token
                    && any_active_controlled_by(state, LEYLINE_OF_THE_VOID, |controller| {
                        controller != owner
                    }))
            {
                change.to_zone = Zone::Exile;
            }
        }
        Zone::Battlefield => {
            if is_token
                || live.zone == Zone::Stack
                || live.zone == Zone::Battlefield
                || crate::linked_aura_operation_v1::show_and_tell_entry_prepared(state, change)
                || crate::eternal_sideboard_s1o_v1::gambit_entry_prepared(state, change.object)
            {
                return;
            }
            let copy = crate::linked_aura_operation_v1::metamorph_mage_copy(state, change.object);
            let printing = copy
                .as_ref()
                .map_or(live.card_def, |copy| copy.copied.card_def);
            let values = copy.as_ref().and_then(|copy| copy.values.as_ref());
            let Some(def) = CARD_DEFS.get(usize::from(printing)) else {
                return;
            };
            if !change.battlefield_manifested_v1
                && !values.is_some_and(|values| values.mods.added_creature)
                && !def
                    .types_for_face(values.map_or(0, |values| values.face_index))
                    .contains(&CardType::Creature)
            {
                return;
            }
            // The Priest is on the battlefield; it does not exile itself.
            let priest = battlefield(state).any(|object| {
                object != change.object && active_named(state, object, CONTAINMENT_PRIEST)
            });
            if priest {
                change.to_zone = Zone::Exile;
            }
        }
        _ => {}
    }
}

// ---- Massacre ----------------------------------------------------------------------

/// Massacre: "If an opponent controls a Plains and you control a Swamp, you
/// may cast this spell without paying its mana cost."
pub(crate) fn massacre_free(state: &GameState, player: PlayerId) -> bool {
    let controls = |who: PlayerId, subtype: Subtype| {
        state.players[who.index()]
            .battlefield
            .iter()
            .any(|&object| {
                state.objects.get(object).zone == Zone::Battlefield
                    && crate::engine::has_effective_subtype(state, object, subtype)
            })
    };
    controls(player.opponent(), Subtype::Plains) && controls(player, Subtype::Swamp)
}

// ---- Lavinia, Azorius Renegade ------------------------------------------------------

/// The live permanents named `name` controlled by `controller`.
pub(crate) fn active_controlled_by(
    state: &GameState,
    name: &str,
    controller: PlayerId,
) -> Vec<ObjectId> {
    battlefield(state)
        .filter(|&object| {
            active_named(state, object, name) && state.objects.get(object).controller == controller
        })
        .collect()
}

/// The lands `player` controls.
fn lands_controlled_by(state: &GameState, player: PlayerId) -> usize {
    battlefield(state)
        .filter(|&object| {
            state.objects.get(object).controller == player
                && crate::engine::object_has_type(state, object, CardType::Land)
        })
        .count()
}

/// The Islands `player` controls.
pub(crate) fn islands_controlled_by(state: &GameState, player: PlayerId) -> u8 {
    let count = battlefield(state)
        .filter(|&object| {
            state.objects.get(object).controller == player
                && crate::engine::object_has_type(state, object, CardType::Land)
                && crate::engine::has_effective_subtype(state, object, Subtype::Island)
        })
        .count();
    u8::try_from(count).unwrap_or(u8::MAX)
}

/// Shared quote and payment restrictions use the selected spell's name,
/// types and mana value. Alternative costs and additional payments do not
/// change those characteristics.
pub(crate) fn cast_prohibited(
    state: &GameState,
    player: PlayerId,
    card: ObjectId,
    method: CastMethodV4,
    x: u16,
    mode: u8,
) -> bool {
    let Some(def) = state
        .objects
        .try_get(card)
        .and_then(|live| CARD_DEFS.get(usize::from(live.card_def)))
    else {
        return false;
    };
    // Breach quotes its second form as Escape with mode 1. Read the same
    // spell as the finalized cast for every restriction, keeping Escape
    // as the payment method in the caller.
    let method = if method == CastMethodV4::Escape
        && mode == 1
        && crate::engine::escape_supports_second_form_v1(def)
    {
        CastMethodV4::Omen
    } else {
        method
    };
    if crate::eternal_sideboard_s1b_v1::mage_prohibits(state, def, method) {
        return true;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w01_v1::cast_prohibited(state, player, def, method) {
        return true;
    }
    // Abeyance (Premodern wave P3d) bars instant and sorcery forms.
    if crate::eternal_premodern_p3d_v1::abeyance_prohibits_cast(state, player, def, method) {
        return true;
    }
    let Ok(types) = crate::source_type_hexproof_v1::spell_types(def, method) else {
        return true;
    };
    if types.contains(CardType::Creature) || crate::eternal_cube_c9c_v1::is_grist_card(def.name) {
        return false;
    }
    let Some((base, x_count)) = spell_mana_value_parts(def, method, mode) else {
        return true;
    };
    let mana_value = base + usize::from(x) * usize::from(x_count);
    crate::eternal_sideboard_s1b_v1::noncreature_cast_prohibited(
        state,
        player,
        mana_value,
        x_count != 0,
    ) || (!active_controlled_by(state, LAVINIA, player.opponent()).is_empty()
        && mana_value > lands_controlled_by(state, player))
}

/// Mana value before substituting X, and the number of X symbols in the
/// chosen spell's mana cost. Cost reductions and prohibitions both need
/// these characteristics before the stack item is finalized.
pub(crate) fn spell_mana_value_parts(
    def: &crate::card_def::CardDef,
    method: CastMethodV4,
    _mode: u8,
) -> Option<(usize, u8)> {
    if method == CastMethodV4::Alternative {
        if def
            .alt_cost
            .is_some_and(|alt| alt.condition == crate::card_def::AltCostCondition::DisguiseFromHand)
        {
            return Some((0, 0));
        }
        if let Some(value) =
            crate::eternal_pauper_pf2c_v1::prototype_stack_mana_value(def, Some(method))
                .or_else(|| crate::eternal_cube_c8a_v1::back_face_mana_value(def.name))
        {
            return Some((usize::from(value), 0));
        }
    }
    // Overload uses the second-form machinery, but its printed mana cost
    // stays unchanged. Genuine split halves and Omen/Adventure use their own.
    let (base, x_count) = if crate::eternal_sideboard_s1d_v1::statics::is_overload(def.name) {
        (usize::from(def.mana_value), def.cost.x_count)
    } else if let Some(value) = crate::standard_cards_v1::room_cast_mana_value(def, method) {
        (usize::from(value), 0)
    } else if method == CastMethodV4::Omen {
        let (cost, _) = def.omen_spell_form()?;
        (usize::from(cost.generic) + cost.pips.len(), cost.x_count)
    } else if crate::eternal_premodern_p1a_v1::statics::split_card(def.name) {
        (
            usize::from(def.cost.generic) + def.cost.pips.len(),
            def.cost.x_count,
        )
    } else {
        (usize::from(def.mana_value), def.cost.x_count)
    };
    #[cfg(feature = "popular-202612-fixtures")]
    let base = crate::popular_w04_v1::split_cost(def, _mode)
        .map_or(base, |cost| usize::from(cost.generic) + cost.pips.len());
    Some((base, x_count))
}

/// Lavinia, Azorius Renegade: records that `spell` was cast with no mana
/// spent while an opponent's Lavinia was in play, for her counter trigger.
/// A cast whose miracle cost was paid as its trigger resolved spent that
/// mana (601.2f, 702.94a), though its resolution cast commits none.
pub(crate) fn note_mana_spent(
    state: &mut GameState,
    spell: ObjectId,
    controller: PlayerId,
    spent: u32,
) {
    let paid_miracle = take_miracle_payment(state, spell);
    if spent != 0
        || paid_miracle
        || active_controlled_by(state, LAVINIA, controller.opponent()).is_empty()
    {
        return;
    }
    let link = live_link(state, spell);
    let unpaid = &mut s1a_state(state).unpaid_casts;
    if !unpaid.contains(&link) {
        unpaid.push(link);
    }
}

/// Lavinia, Azorius Renegade: records that the miracle cost of the hand
/// incarnation `card` was paid while an opponent of its controller has a
/// Lavinia in play, so its resolution cast counts as having spent mana.
pub(crate) fn note_miracle_paid(state: &mut GameState, card: ObjectLinkV4, controller: PlayerId) {
    if active_controlled_by(state, LAVINIA, controller.opponent()).is_empty() {
        return;
    }
    let payments = &mut s1a_state(state).miracle_payments;
    if !payments.contains(&card) {
        payments.push(card);
    }
}

/// Removes the records of paid miracle costs for `spell`, returning whether
/// one was for the hand incarnation just before its stack incarnation.
fn take_miracle_payment(state: &mut GameState, spell: ObjectId) -> bool {
    let Some(recorded) = read_state(state) else {
        return false;
    };
    if !recorded
        .miracle_payments
        .iter()
        .any(|card| card.object == spell)
    {
        return false;
    }
    let hand = state
        .objects
        .get(spell)
        .zone_change_count
        .checked_sub(1)
        .map(|zone_change_count| ObjectLinkV4 {
            object: spell,
            zone_change_count,
        });
    let payments = &mut s1a_state(state).miracle_payments;
    let paid = hand.is_some_and(|hand| payments.contains(&hand));
    payments.retain(|card| card.object != spell);
    paid
}
