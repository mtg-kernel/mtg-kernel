//! Static abilities and engine hooks of the wave P3a cards: Crimson
//! Acolyte's printed protection from red, True Believer's player shroud,
//! Cursed Totem's prohibition, Chill's tax on red spells and Sphere of Law's
//! prevention.

use super::{CHILL, CRIMSON_ACOLYTE, CURSED_TOTEM, SPHERE_OF_LAW, TRUE_BELIEVER};
use crate::card_def::{AltCostCondition, CardDef, CardType};
use crate::eternal_legacy_e9a_v1::active_named;
use crate::event::DamageProposed;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::{Cost, ManaColor, Pip};
use crate::state::{CastMethodV4, GameState, Target, Zone};

/// The definition ids of the cards whose statics the engine asks about on
/// hot paths, so those checks compare ids before names.
struct StaticIds {
    chill: Option<u16>,
    cursed_totem: Option<u16>,
    sphere_of_law: Option<u16>,
    true_believer: Option<u16>,
}

fn static_ids() -> &'static StaticIds {
    static IDS: std::sync::OnceLock<StaticIds> = std::sync::OnceLock::new();
    IDS.get_or_init(|| StaticIds {
        chill: crate::card_def::card_id_by_name(CHILL),
        cursed_totem: crate::card_def::card_id_by_name(CURSED_TOTEM),
        sphere_of_law: crate::card_def::card_id_by_name(SPHERE_OF_LAW),
        true_believer: crate::card_def::card_id_by_name(TRUE_BELIEVER),
    })
}

/// The battlefield permanents with definition `id`, named `name`, whose
/// printed abilities apply, controlled by `controller` if given. Compares
/// definition ids first.
pub(crate) fn active_with_id<'a>(
    state: &'a GameState,
    id: Option<u16>,
    name: &'a str,
    controller: Option<PlayerId>,
) -> impl Iterator<Item = ObjectId> + 'a {
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(move |player| state.players[player.index()].battlefield.iter().copied())
        .filter(move |&object| {
            id.is_some_and(|id| state.objects.get(object).card_def == id)
                && active_named(state, object, name)
                && controller.is_none_or(|player| state.objects.get(object).controller == player)
        })
}

const fn red() -> u8 {
    crate::card_def::mana_color_mask(ManaColor::R)
}

// ---- Protection and shroud --------------------------------------------------------------

/// Crimson Acolyte: "Protection from red", as a color mask. Wave E6b's
/// checks apply it to targeting, blocking, damage and attachments.
pub(crate) fn protection_mask(state: &GameState, host: ObjectId) -> u8 {
    if active_named(state, host, CRIMSON_ACOLYTE) {
        crate::text_color_change_v1::text_color_mask(state, host, red())
    } else {
        0
    }
}

/// True Believer: "You have shroud." Whether `player` controls a True
/// Believer whose ability applies.
pub(crate) fn player_has_shroud(state: &GameState, player: PlayerId) -> bool {
    active_with_id(
        state,
        static_ids().true_believer,
        TRUE_BELIEVER,
        Some(player),
    )
    .next()
    .is_some()
}

// ---- Cursed Totem -----------------------------------------------------------------------

/// Cursed Totem: "Activated abilities of creatures can't be activated."
/// Whether it stops `object`'s: a creature on the battlefield (an animated
/// land or enchantment while animated), mana abilities included. Creature
/// cards in other zones keep theirs (cycling, ninjutsu).
pub(crate) fn activations_prohibited(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .is_some_and(|live| live.zone == Zone::Battlefield)
        && active_with_id(state, static_ids().cursed_totem, CURSED_TOTEM, None)
            .next()
            .is_some()
        && crate::engine::object_has_type(state, object, CardType::Creature)
}

// ---- Chill -------------------------------------------------------------------------------

/// Chill adds {2} for each matching color word, including on a spell cast
/// without paying its mana cost.
pub(crate) fn chill_tax(state: &GameState, colors: u8) -> u32 {
    if colors == 0 {
        return 0;
    }
    let matching = active_with_id(state, static_ids().chill, CHILL, None)
        .filter(|&chill| {
            let color = crate::text_color_change_v1::text_color(state, chill, ManaColor::R);
            colors & crate::card_def::mana_color_mask(color) != 0
        })
        .count();
    u32::try_from(matching).map_or(u32::MAX, |count| count.saturating_mul(2))
}

/// The colors of the spell `definition` becomes when cast as `method`'s form
/// (601.2a): a split half's or an Adventure's own cost's, none face down
/// (disguise and morph), with the applicable layer 5 effects.
pub(crate) fn form_colors(
    state: &GameState,
    definition: &CardDef,
    method: CastMethodV4,
    _mode: u8,
) -> u8 {
    if let Some(lattice) = crate::eternal_sideboard_s1f_v1::lattice_timestamp(state) {
        return crate::eternal_legacy_e9a_v1::statics::painter_mask_after(state, Some(lattice));
    }
    let face_down = method == CastMethodV4::Alternative
        && definition
            .alt_cost
            .is_some_and(|alt| alt.condition == AltCostCondition::DisguiseFromHand);
    let own = if face_down {
        0
    } else if method == CastMethodV4::Alternative
        && (definition.name == crate::eternal_cube_c8a_v1::JENNIFER_WALTERS
            || definition
                .alt_cost
                .is_some_and(|alt| alt.condition == AltCostCondition::DisturbV1))
    {
        let face = definition.transform_face.as_ref();
        crate::card_def::mana_colors_mask(face.map_or(definition.colors, |back| back.colors))
    } else if method == CastMethodV4::Alternative
        && definition
            .alt_cost
            .is_some_and(|alt| alt.condition == AltCostCondition::PrototypeV1)
    {
        crate::eternal_pauper_pf2c_v1::prototype_profile(definition).map_or_else(
            || crate::card_def::mana_colors_mask(definition.colors),
            |profile| profile.color_mask,
        )
    } else if method == CastMethodV4::Omen
        || crate::eternal_premodern_p1a_v1::statics::split_card(definition.name)
    {
        split_or_omen_colors(definition, method == CastMethodV4::Omen)
    } else {
        crate::card_def::mana_colors_mask(definition.colors)
    };
    #[cfg(feature = "popular-202612-fixtures")]
    let own = if crate::popular_w04_v1::has_fuse(definition) {
        crate::popular_w04_v1::mode_colors(_mode)
    } else {
        own
    };
    own | crate::eternal_legacy_e9a_v1::statics::painter_mask(state)
}

/// Intrinsic colors for the quote and the spell on the stack. Overload
/// shares the second-form machinery but keeps the printed mana cost
/// (118.9c). Damn stays black even when cast for {2}{W}{W}.
pub(crate) fn split_or_omen_colors(definition: &CardDef, second: bool) -> u8 {
    if crate::eternal_sideboard_s1d_v1::statics::is_overload(definition.name) {
        crate::card_def::mana_colors_mask(definition.colors)
    } else if second {
        definition.omen_spell_form().map_or_else(
            || crate::card_def::mana_colors_mask(definition.colors),
            |(cost, _)| cost_colors(cost),
        )
    } else {
        cost_colors(definition.cost)
    }
}

/// The colors of `cost`'s mana symbols (202.2), as a mask.
fn cost_colors(cost: Cost) -> u8 {
    let color_mask = |color: ManaColor| {
        if color == ManaColor::C {
            0
        } else {
            crate::card_def::mana_color_mask(color)
        }
    };
    cost.pips.iter().fold(0, |mask, pip| {
        mask | match *pip {
            Pip::Colored(color) | Pip::Phyrexian(color) | Pip::PhyrexianAnyColor(color) => {
                color_mask(color)
            }
            Pip::Hybrid(first, second) => color_mask(first) | color_mask(second),
        }
    })
}

// ---- Sphere of Law -----------------------------------------------------------------------

/// Sphere of Law: "If a red source would deal damage to you, prevent 2 of
/// that damage." Reduces `damage` by 2 for each Sphere of Law whose ability
/// applies that its target player controls, when the damage's source is red.
/// Whether that prevents all of it. The caller skips it when damage can't be
/// prevented.
pub(crate) fn sphere_of_law_prevents(state: &GameState, damage: &mut DamageProposed) -> bool {
    let spheres = applicable_spheres(state, damage).count();
    if spheres == 0 {
        return false;
    }
    let prevented = i32::try_from(spheres).map_or(i32::MAX, |count| count.saturating_mul(2));
    damage.amount = damage.amount.saturating_sub(prevented).max(0);
    damage.amount == 0
}

/// Keep each Sphere distinct when the affected player may interleave other effects.
pub(crate) fn applicable_spheres<'a>(
    state: &'a GameState,
    damage: &DamageProposed,
) -> impl Iterator<Item = ObjectId> + 'a {
    let target = match damage.target {
        Target::Player(player) if damage.amount > 0 => {
            let colors = crate::event::damage_color_mask(state, damage);
            (colors != 0).then_some((player, colors))
        }
        _ => None,
    };
    target.into_iter().flat_map(move |(owner, colors)| {
        active_with_id(
            state,
            static_ids().sphere_of_law,
            SPHERE_OF_LAW,
            Some(owner),
        )
        .filter(move |&sphere| {
            let color = crate::text_color_change_v1::text_color(state, sphere, ManaColor::R);
            colors & crate::card_def::mana_color_mask(color) != 0
        })
    })
}

/// Coarse operation ownership uses the same active Sphere matcher as damage.
pub(crate) fn has_sphere_of_law(state: &GameState, player: PlayerId) -> bool {
    active_with_id(
        state,
        static_ids().sphere_of_law,
        SPHERE_OF_LAW,
        Some(player),
    )
    .next()
    .is_some()
}
