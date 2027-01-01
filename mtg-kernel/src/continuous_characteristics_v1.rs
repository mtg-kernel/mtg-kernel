//! Exact attachments and timestamp ordering for creature-Aura overrides.

use crate::card_def::{AttachmentDef, CardType, CreatureCharacteristicsOverrideDef, CARD_DEFS};
use crate::ids::ObjectId;
use crate::state::{GameState, ObjectLinkV4, Zone};

pub(crate) fn creature_override(
    state: &GameState,
    host: ObjectId,
) -> Option<(CreatureCharacteristicsOverrideDef, u64)> {
    if !cfg!(feature = "limited-fdn-fixtures") {
        return None;
    }
    let object = state.objects.try_get(host)?;
    if object.zone != Zone::Battlefield {
        return None;
    }
    let host_link = Some(ObjectLinkV4 {
        object: host,
        zone_change_count: object.zone_change_count,
    });
    object
        .attachments
        .iter()
        .filter_map(|&aura| {
            let source = state.objects.try_get(aura)?;
            if source.zone != Zone::Battlefield || source.v4.attached_to != host_link {
                return None;
            }
            let definition = CARD_DEFS.get(source.card_def as usize)?;
            if !definition.is_executable() {
                return None;
            }
            let AttachmentDef::AuraCreatureOverride(characteristics) = definition.attachment?
            else {
                return None;
            };
            Some((characteristics, source.v4.layer_timestamp.unwrap_or(0)))
        })
        .max_by_key(|(_, timestamp)| *timestamp)
}

pub(crate) fn removal_timestamp(state: &GameState, host: ObjectId) -> Option<u64> {
    removal_timestamp_with(state, host, true, true)
}

/// Dress Down: "Creatures lose all abilities." The timestamp of the latest one that
/// took the abilities of `host`.
pub(crate) fn dress_down_timestamp(state: &GameState, host: ObjectId) -> Option<u64> {
    if state.objects.try_get(host)?.v4.face_down_v1.is_some() {
        dress_down_over_face_down(state, host)
    } else {
        crate::eternal_legacy_e7a_v1::removal_timestamp(state, host)
    }
}

/// When a Dress Down took the abilities of the face-down permanent `host`. That is a
/// 2/2 creature whatever its card is (708.2a), unless Swift Reconfiguration made it a
/// Vehicle. So the answer never depends on the hidden card (#1506).
///
/// A Dress Down that lost its own ability, for example as Oko's Elk, takes none
/// (613.8). If some are creatures, one that isn't takes the ability of those. If all
/// are, the earliest takes the ability of the others.
fn dress_down_over_face_down(state: &GameState, host: ObjectId) -> Option<u64> {
    let live = state.objects.try_get(host)?;
    if live.zone != Zone::Battlefield
        || crate::eternal_cube_c9b_v1::swift_reconfiguration_type_override(
            state,
            host,
            CardType::Creature,
        ) == Some(false)
    {
        return None;
    }
    let mut lasting: Option<u64> = None;
    let mut animated: Option<u64> = None;
    for &(link, timestamp) in &state.eternal_v1.as_ref()?.e7a.dress_downs {
        let works = state.objects.try_get(link.object).is_some_and(|dress| {
            dress.zone == Zone::Battlefield
                && dress.zone_change_count == link.zone_change_count
                && dress.v4.face_down_v1.is_none()
                && CARD_DEFS
                    .get(usize::from(dress.card_def))
                    .is_some_and(|def| def.name == "Dress Down")
        }) && granted_ability_removal_timestamp(state, link.object).is_none();
        if !works {
            continue;
        }
        if crate::engine::object_has_type(state, link.object, CardType::Creature) {
            animated = Some(animated.map_or(timestamp, |other| other.min(timestamp)));
        } else {
            lasting = lasting.max(Some(timestamp));
        }
    }
    lasting.or(animated)
}

/// Whether a ward that is later than Dress Down still counts for the face-down
/// permanent `host` (613.7): its card isn't a creature card, and nothing else took its
/// abilities. A hidden creature card has no such ward yet. That still tells the two
/// apart and is left for #1719, because a ward that is new there would meet the open
/// faults of every ward (#1346, #1604).
pub(crate) fn keeps_wards_after_dress_down(state: &GameState, host: ObjectId) -> bool {
    cfg!(feature = "eternal-fixtures")
        && state.objects.try_get(host).is_some_and(|live| {
            live.v4.face_down_v1.is_some()
                && CARD_DEFS
                    .get(usize::from(live.card_def))
                    .is_some_and(|def| {
                        !def.types_for_face(live.v4.face_index)
                            .contains(&CardType::Creature)
                    })
        })
        && crate::eternal_cube_c9b_v1::swift_reconfiguration_type_override(
            state,
            host,
            CardType::Creature,
        )
        .is_none()
        && removal_timestamp_with(state, host, true, false).is_none()
}

/// The latest effect that also removes abilities other effects granted
/// `host`, those with earlier timestamps (613.7). A land-type setter
/// (Harbinger of the Seas, the moons) is left out: under 305.7 the land loses
/// only the abilities from its rules text and keeps granted ones, whatever
/// the timestamps.
pub(crate) fn granted_ability_removal_timestamp(state: &GameState, host: ObjectId) -> Option<u64> {
    removal_timestamp_with(state, host, false, true)
}

/// Whether an ability granted to `host` by an effect with `timestamp` still
/// applies: no removal that reaches granted abilities is later (613.7). A
/// land-type setter never removes it (305.7).
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn grant_survives_land_type_setters(
    state: &GameState,
    host: ObjectId,
    timestamp: u64,
) -> bool {
    granted_ability_removal_timestamp(state, host).is_none_or(|removed_at| timestamp > removed_at)
}

/// Whether `host` keeps the mana ability that comes with a basic land type
/// it has (305.6). That ability is intrinsic to the type, not a grant, so it
/// does not compete with a removal of all abilities by timestamp: any such
/// removal (Dress Down, Alpine Moon, an Elk) takes it away, because layer 6
/// applies after every type change of layer 4 (613.1). A land-type setter is
/// not such a removal (305.7). Only a true layer-6 grant (Abundant Growth's,
/// Petrified Hamlet's) uses `grant_survives_land_type_setters` instead.
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn land_type_mana_survives(state: &GameState, host: ObjectId) -> bool {
    granted_ability_removal_timestamp(state, host).is_none()
}

fn removal_timestamp_with(
    state: &GameState,
    host: ObjectId,
    land_type_setters: bool,
    dress_down: bool,
) -> Option<u64> {
    let removals = creature_override(state, host)
        .filter(|(characteristics, _)| characteristics.loses_abilities)
        .map(|(_, timestamp)| timestamp)
        .into_iter()
        .chain(land_override_timestamp(state, host))
        .chain(crate::standard_creatures_v1::removal_timestamp(state, host))
        .chain(if cfg!(feature = "eternal-fixtures") {
            // Oko, Thief of Crowns's Elks.
            crate::eternal_e5a_v1::statics::removal_timestamp(state, host)
        } else {
            None
        })
        .chain(if cfg!(feature = "eternal-fixtures") && dress_down {
            dress_down_timestamp(state, host)
        } else {
            None
        })
        .chain(if cfg!(feature = "eternal-fixtures") {
            // Harbinger of the Seas: nonbasic lands are Islands (305.7).
            if land_type_setters {
                crate::eternal_legacy_e8a_v1::statics::removal_timestamp(state, host)
            } else {
                crate::eternal_legacy_e8a_v1::statics::granted_ability_removal_timestamp(
                    state, host,
                )
            }
        } else {
            None
        })
        .chain(if cfg!(feature = "eternal-fixtures") {
            // Azure Beastbinder's target and Unable to Scream's host (wave
            // S1e).
            crate::eternal_sideboard_s1e_v1::removal_timestamp(state, host)
        } else {
            None
        })
        .chain(if cfg!(feature = "eternal-fixtures") {
            // The Wondrous Wasp's target (Vintage Cube wave C7c).
            crate::eternal_cube_c7c_v1::removal_timestamp(state, host)
        } else {
            None
        })
        .max();
    #[cfg(feature = "popular-202612-fixtures")]
    let removals = removals.max(crate::popular_w07_v1::removal_timestamp(state, host));
    removals
}

/// Moon uses the same exact two-way incarnation link as other Auras. Do not
/// ask the host's effective type here: that query itself depends on this layer.
pub(crate) fn land_override_timestamp(state: &GameState, host: ObjectId) -> Option<u64> {
    if !cfg!(feature = "limited-fdn-fixtures") {
        return None;
    }
    let object = state.objects.try_get(host)?;
    if object.zone != Zone::Battlefield {
        return None;
    }
    object
        .attachments
        .iter()
        .copied()
        .filter_map(|aura| land_override_source_timestamp(state, host, aura))
        .max()
}

pub(crate) fn land_override_source_timestamp(
    state: &GameState,
    host: ObjectId,
    aura: ObjectId,
) -> Option<u64> {
    if !cfg!(feature = "limited-fdn-fixtures") {
        return None;
    }
    let object = state.objects.try_get(host)?;
    if object.zone != Zone::Battlefield {
        return None;
    }
    let link = Some(ObjectLinkV4 {
        object: host,
        zone_change_count: object.zone_change_count,
    });
    let source = state.objects.try_get(aura)?;
    if aura == host
        || source.zone != Zone::Battlefield
        || source.v4.attached_to != link
        || source.v4.face_down_v1.is_some()
        || object.attachments.iter().filter(|&&id| id == aura).count() != 1
        || creature_override(state, aura).is_some_and(|(c, _)| c.loses_abilities)
        || crate::standard_creatures_v1::removal_timestamp(state, aura).is_some()
    {
        return None;
    }
    let definition = CARD_DEFS.get(source.card_def as usize)?;
    (definition.is_executable() && definition.attachment == Some(AttachmentDef::AuraLandOverride))
        .then_some(source.v4.layer_timestamp.unwrap_or(0))
}

/// Witness and Oko set only Creature in layer 4. Later Moon replaces that with only
/// Land; a later animation can subsequently add Creature/Artifact again.
pub(crate) fn land_type_timestamp(state: &GameState, host: ObjectId) -> Option<u64> {
    let timestamp = land_override_timestamp(state, host)?;
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_e5a_v1::statics::elk_timestamp(state, host).is_some_and(|elk| elk > timestamp)
    {
        return None;
    }
    creature_override(state, host)
        .is_none_or(|(_, other)| timestamp > other)
        .then_some(timestamp)
}

pub(crate) fn land_colorless(state: &GameState, host: ObjectId) -> bool {
    land_type_timestamp(state, host)
        .is_some_and(|timestamp| survives_creature_colors(state, host, timestamp))
}

/// Check a color setter against creature Auras, upgrades and animations.
pub(crate) fn survives_creature_colors(state: &GameState, host: ObjectId, timestamp: u64) -> bool {
    creature_override(state, host).is_none_or(|(_, other)| timestamp > other)
        && state
            .objects
            .get(host)
            .v4
            .creature_upgrade
            .as_ref()
            .and_then(|upgrade| upgrade.color)
            .is_none_or(|(_, other)| timestamp > other)
        && animation(state, host).is_none_or(|(a, other)| a.colors.is_empty() || timestamp > other)
}

pub(crate) fn later_land_animation(state: &GameState, host: ObjectId, timestamp: u64) -> bool {
    state
        .objects
        .get(host)
        .v4
        .creature_upgrade
        .as_ref()
        .and_then(|upgrade| upgrade.temporary_creature)
        .is_some_and(|(_, _, other)| other > timestamp)
}

/// The granted ability survives only the later layer-6 ability removals. It
/// is independent of the original card's printed mana abilities and amounts.
pub(crate) fn land_grants_colorless_mana(state: &GameState, host: ObjectId) -> bool {
    land_override_timestamp(state, host)
        .is_some_and(|timestamp| removal_timestamp(state, host) == Some(timestamp))
}

pub(crate) fn is_land_subtype(id: u16) -> bool {
    use crate::card_def::Subtype as S;
    matches!(
        S::from_stable_id(id),
        Some(
            S::Forest
                | S::Island
                | S::Mountain
                | S::Plains
                | S::Swamp
                | S::Gate
                | S::Urzas
                | S::Tower
                | S::PowerPlant
                | S::Mine
                | S::Desert
                | S::Sphere
                | S::Town
        )
    )
}

/// Existing observations do not describe the new type/ability/mana override.
/// Select only a face the viewer actually knows. Unknown opposing hands,
/// libraries and neutral face-down sources never select this refusal.
pub(crate) fn refuse_land_override_consumer(
    state: &GameState,
    viewer: crate::ids::PlayerId,
) -> Result<(), String> {
    require_land_override_scope(state, viewer, None)
}

pub(crate) fn require_land_override_scope(
    state: &GameState,
    viewer: crate::ids::PlayerId,
    allowed: Option<u16>,
) -> Result<(), String> {
    let selected = state.objects.iter().any(|(id, object)| {
        Some(object.card_def) != allowed
            && object.v4.face_down_v1.is_none()
            && (matches!(
                object.zone,
                Zone::Battlefield | Zone::Graveyard | Zone::Exile | Zone::Stack | Zone::Command
            ) || (object.zone == Zone::Hand
                && (object.owner == viewer
                    || state
                        .known_hand_cards(viewer, object.owner)
                        .iter()
                        .any(|entry| {
                            entry.object == id
                                && entry.zone_change_count == object.zone_change_count
                        }))))
            && CARD_DEFS
                .get(usize::from(object.card_def))
                .is_some_and(|def| def.attachment == Some(AttachmentDef::AuraLandOverride))
    });
    if selected {
        Err(
            "land-only Aura characteristics and granted mana require a complete consumer successor"
                .into(),
        )
    } else {
        Ok(())
    }
}

pub(crate) fn printed_abilities_active(state: &GameState, source: ObjectId) -> bool {
    state
        .objects
        .try_get(source)
        .is_none_or(|object| object.v4.face_down_v1.is_none())
        && removal_timestamp(state, source).is_none()
}

pub(crate) fn has_printed_cant_block(name: &str) -> bool {
    cfg!(feature = "limited-fdn-fixtures") && name == "Vampire Soulcaller"
}

pub(crate) fn printed_cant_block(state: &GameState, source: ObjectId) -> bool {
    state.objects.try_get(source).is_some_and(|object| {
        object.zone == Zone::Battlefield
            && CARD_DEFS
                .get(usize::from(object.card_def))
                .is_some_and(|def| has_printed_cant_block(def.name))
            && printed_abilities_active(state, source)
    })
}

pub(crate) fn grant_survives(state: &GameState, host: ObjectId, timestamp: u64) -> bool {
    removal_timestamp(state, host).is_none_or(|removed_at| timestamp > removed_at)
}

/// Whether an ability that an effect with `timestamp` gave `host` in layer 6
/// still applies: no later effect removed the abilities other effects
/// granted it (613.7). A land-type setter is no such effect (305.7), so a
/// grant to a land under a moon keeps applying.
pub(crate) fn granted_ability_survives(state: &GameState, host: ObjectId, timestamp: u64) -> bool {
    granted_ability_removal_timestamp(state, host).is_none_or(|removed_at| timestamp > removed_at)
}

// ---- Ward from another permanent beside an ability removal ----------------------------

/// When a permanent got the ability that gives other creatures ward.
enum WardGrantStart {
    /// At this timestamp.
    At(u64),
    /// Right after the event at this place in the game's history.
    After(usize),
}

/// Whether `host` still has the ward that `source`, a permanent with its
/// abilities, gives it. A later effect that removes all abilities of `host`
/// takes the ward (613.7).
///
/// Only the plain removals of [`sure_removal_timestamp`] count, and only if
/// they are surely later. The game still keeps some removals that have ended
/// (#1603), an older save can hold more (#1502), and the game doesn't know every
/// timestamp (#1541). Any other removal takes no ward, and never changes what a
/// plain one does.
pub(crate) fn granted_ward_survives(state: &GameState, host: ObjectId, source: ObjectId) -> bool {
    let Some(removed_at) = sure_removal_timestamp(state, host) else {
        return true;
    };
    match ward_grant_start(state, source) {
        Some(WardGrantStart::At(granted_at)) => removed_at <= granted_at,
        Some(WardGrantStart::After(place)) => !surely_after(state, removed_at, place),
        None => true,
    }
}

/// The latest plain removal that surely takes the abilities of `host`: Unable
/// to Scream, Witness Protection, Dress Down, or Azure Beastbinder's effect. A
/// face-down `host` has none here, so that nothing depends on the card it
/// hides.
///
/// Three others don't count yet. A game saved under rules 91 can still hold
/// the effect of a Tishana's Tidebinder that phased out, which ended it, and
/// nothing in the save shows that. A game saved before #1502 was repaired can
/// still hold the effect of a Wondrous Wasp that phased out and came back. A
/// game imported from an older infoset export can hold a wrong time for Oko's
/// (#1711).
fn sure_removal_timestamp(state: &GameState, host: ObjectId) -> Option<u64> {
    let live = state
        .objects
        .try_get(host)
        .filter(|live| live.zone == Zone::Battlefield && live.v4.face_down_v1.is_none())?;
    let link = ObjectLinkV4 {
        object: host,
        zone_change_count: live.zone_change_count,
    };
    let latest = live
        .attachments
        .iter()
        .filter(|&&aura| aura != host && removal_aura_applies(state, aura, link))
        .filter_map(|&aura| state.objects.get(aura).v4.layer_timestamp)
        .max();
    let Some(eternal) = state
        .eternal_v1
        .as_ref()
        .filter(|_| cfg!(feature = "eternal-fixtures"))
    else {
        return latest;
    };
    let beastbinders = eternal
        .s1e
        .bound
        .iter()
        .filter(|bound| bound.host == link)
        .map(|bound| bound.timestamp);
    let is_creature =
        crate::engine::object_has_type(state, host, crate::card_def::CardType::Creature);
    let dress_downs = eternal
        .e7a
        .dress_downs
        .iter()
        .filter(|(dress, _)| is_creature && dress_down_applies(state, *dress))
        .filter_map(|(dress, _)| state.objects.get(dress.object).v4.layer_timestamp);
    beastbinders.chain(dress_downs).chain(latest).max()
}

/// Whether `aura` is Unable to Scream or Witness Protection, is attached to
/// `host`, and surely has been a working Aura since it was cast. One that was
/// a creature should have gone to the graveyard (303.4d), but the game leaves
/// it attached.
fn removal_aura_applies(state: &GameState, aura: ObjectId, host: ObjectLinkV4) -> bool {
    let Some(live) = state.objects.try_get(aura) else {
        return false;
    };
    let Some(definition) = CARD_DEFS.get(usize::from(live.card_def)) else {
        return false;
    };
    let removes = match definition.attachment {
        Some(AttachmentDef::AuraCreatureOverride(characteristics)) => {
            characteristics.loses_abilities
        }
        _ => {
            cfg!(feature = "eternal-fixtures")
                && definition.name == crate::eternal_sideboard_s1e_v1::UNABLE_TO_SCREAM
        }
    };
    removes
        && definition.is_executable()
        && live.zone == Zone::Battlefield
        && live.v4.attached_to == Some(host)
        && works_untouched_since_cast(state, aura)
}

/// Whether `dress` is a Dress Down that surely takes the abilities of all
/// creatures. One that is a creature itself can lose its ability to another
/// (613.8b), so it isn't counted.
fn dress_down_applies(state: &GameState, dress: ObjectLinkV4) -> bool {
    on_battlefield(state, dress)
        && CARD_DEFS
            .get(usize::from(state.objects.get(dress.object).card_def))
            .is_some_and(|definition| definition.name == "Dress Down")
        && works_untouched_since_cast(state, dress.object)
}

/// Whether the enchantment `object` is face up, no creature and has its
/// abilities, was cast, and has never been a target since it resolved.
///
/// Nothing enters together with a spell that resolves, so its timestamp has a
/// sure place in the order (613.7m). And it was the same all that time: only
/// effects with a target make an Aura a creature or take an enchantment's
/// abilities, unless it is a creature.
fn works_untouched_since_cast(state: &GameState, object: ObjectId) -> bool {
    use crate::event::CommittedEvent as E;
    use crate::event_history_v1::EventKindV1 as K;
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    if !printed_abilities_active(state, object)
        || crate::engine::object_has_type(state, object, crate::card_def::CardType::Creature)
    {
        return false;
    }
    let mut untouched = false;
    let kinds = [K::ZoneChange, K::CreateToken, K::Targeted];
    for (_, event) in state.engine.event_history.of_kinds_v2(&kinds) {
        match event {
            E::ZoneChange {
                object: entered,
                from,
                to: Zone::Battlefield,
                ..
            } if *entered == object => untouched = *from == Zone::Stack,
            E::CreateToken {
                object: entered, ..
            } if *entered == object => untouched = false,
            E::Targeted {
                target,
                target_zone_change_count,
                ..
            } if *target == object && *target_zone_change_count == live.zone_change_count => {
                untouched = false;
            }
            _ => {}
        }
    }
    untouched
}

/// When `source` surely got the abilities it has now. `None` if the game
/// doesn't know: it has no record of when an Assimilation Aegis, a Shifting
/// Woodland or Curie made its copy.
fn ward_grant_start(state: &GameState, source: ObjectId) -> Option<WardGrantStart> {
    use crate::copy_entry_v1::ProvenanceV1 as P;
    use crate::event::CommittedEvent as E;
    use crate::event_history_v1::EventKindV1 as K;
    let live = state.objects.try_get(source)?;
    let entered_at = live.v4.layer_timestamp?;
    let link = ObjectLinkV4 {
        object: source,
        zone_change_count: live.zone_change_count,
    };
    if crate::standard_cards_v1::active_aegis_copy(state, source)
        || state
            .eternal_v1
            .as_ref()
            .is_some_and(|eternal| eternal.e7a.copies.iter().any(|copy| copy.host == link))
    {
        return None;
    }
    let saheeli = crate::eternal_cube_c8b_v1::has_saheeli_copy(state, source);
    let absorbing = crate::eternal_cube_c8c_v1::is_absorbing_copy(state, source);
    let (mut entered, mut copied, mut place) = (false, false, None);
    let kinds = [
        K::ZoneChange,
        K::CreateToken,
        K::TurnedFaceUp,
        K::CopyEntryProvenanceV1,
    ];
    for (at, event) in state.engine.event_history.of_kinds_v2(&kinds) {
        match event {
            E::ZoneChange {
                object,
                to: Zone::Battlefield,
                ..
            }
            | E::CreateToken { object, .. }
                if *object == source =>
            {
                (entered, copied, place) = (true, false, None);
            }
            // It gets a new timestamp (613.7f), but not in the game (#1541).
            E::TurnedFaceUp {
                object,
                zone_change_count,
            } if *object == source && *zone_change_count == link.zone_change_count => {
                place = Some(at);
            }
            E::CopyEntryProvenanceV1 { journal } => {
                let copy = match journal.as_ref() {
                    P::SaheeliApplied { host, .. } => saheeli && *host == link,
                    P::AbsorbingCopyApplied { host, .. } => absorbing && *host == link,
                    _ => false,
                };
                if copy {
                    (copied, place) = (true, Some(at));
                }
            }
            _ => {}
        }
    }
    if !entered || ((saheeli || absorbing) && !copied) {
        return None;
    }
    Some(place.map_or(WardGrantStart::At(entered_at), WardGrantStart::After))
}

/// Whether `timestamp` is surely later than the event at `place` in the
/// game's history: a permanent that entered after that event has no later one.
fn surely_after(state: &GameState, timestamp: u64, place: usize) -> bool {
    use crate::event::CommittedEvent as E;
    let later = state.engine.event_history.range_v2((place + 1)..);
    later.iter().any(|event| {
        let (E::ZoneChange {
            object,
            to: Zone::Battlefield,
            ..
        }
        | E::CreateToken { object, .. }) = event
        else {
            return false;
        };
        state.objects.try_get(*object).is_some_and(|live| {
            live.zone == Zone::Battlefield
                && live
                    .v4
                    .layer_timestamp
                    .is_some_and(|entered| entered <= timestamp)
        })
    })
}

fn on_battlefield(state: &GameState, link: ObjectLinkV4) -> bool {
    state.objects.try_get(link.object).is_some_and(|live| {
        live.zone == Zone::Battlefield && live.zone_change_count == link.zone_change_count
    })
}

/// What is left of the `keywords` that a resolved spell or ability gave a
/// permanent, if the abilities it gave `survive` or not. "Can't be blocked this
/// turn" is a quality and no ability (113.12), so no loss of abilities ends it.
/// Every other keyword here is an ability.
pub(crate) fn kept_keywords(
    keywords: crate::card_def::Keywords,
    survive: bool,
) -> crate::card_def::Keywords {
    use crate::card_def::Keywords;
    if survive {
        keywords
    } else {
        Keywords(keywords.0 & Keywords::CANT_BE_BLOCKED.0)
    }
}

/// The source of a resolved animation, independent of the current copy
/// and of later Aura settings. This lookup cannot query abilities or types:
/// Dress Down needs the layer 4 result to decide which abilities it removes.
pub(crate) fn own_animation(
    object: &crate::state::GameObject,
) -> Option<(
    &'static crate::card_def::CardDef,
    crate::card_def::AnimationDef,
    u64,
)> {
    let timestamp = object.v4.animation_timestamp?;
    let source = object.v4.animation_source_v1.unwrap_or(object.card_def);
    let definition = CARD_DEFS.get(usize::from(source))?;
    Some((definition, definition.animation?, timestamp))
}

/// A later base power and toughness setting from Zoetic Glyph leaves the
/// earlier animation's layer 6 grants in place. Compare each grant to ability
/// loss at its own timestamp. A prohibition on blocking isn't an ability.
pub(crate) fn animation_keywords(state: &GameState, id: ObjectId) -> crate::card_def::Keywords {
    use crate::card_def::Keywords;
    let active = animation(state, id);
    let mut result = active.map_or(Keywords::NONE, |(animation, timestamp)| {
        kept_keywords(
            animation.keywords,
            granted_ability_survives(state, id, timestamp),
        )
    });
    if let Some((_, animation, timestamp)) = state
        .objects
        .try_get(id)
        .filter(|object| object.zone == Zone::Battlefield)
        .and_then(own_animation)
    {
        if active.is_none_or(|(_, current)| current != timestamp) {
            let survives = active.is_some() && granted_ability_survives(state, id, timestamp);
            result = result | kept_keywords(animation.keywords, survives);
        }
    }
    result
}

/// The active `CardDef::animation` of a battlefield incarnation and the
/// timestamp of the ability that applied it. An Aura creature override
/// replaces every earlier animation. An activation that resolves after the
/// Aura attached applies over it (613.7). Animations from other Auras still
/// yield to the override in either order.
///
/// Under the Aura there is no animation at all, not even a real later one, in two
/// cases. They stay as they were before #1442:
/// - `standard_cards_v1::copies_leave_its_card_open` says so: a copy was recorded
///   for this permanent in this stay, or the card it shows now differs from the
///   first one recorded for it, in this stay or an earlier one. That doesn't tell
///   which copy it was, or whether it came before the activation or after it.
/// - It is a token. In a game from an older save it can be a copy of a permanent
///   that shows the wrong card (#1211), and the game may have no record of that.
pub(crate) fn animation(
    state: &GameState,
    id: ObjectId,
) -> Option<(crate::card_def::AnimationDef, u64)> {
    let candidates = animation_candidates(state, id)?;
    let Some((_, overridden_at)) = creature_override(state, id) else {
        return candidates.max_by_key(|(_, timestamp)| *timestamp);
    };
    // A copy effect may have changed the definition since the activation (CR 707.4).
    // What is read here is the current one, so the Aura stays alone.
    let permanent = state.objects.get(id);
    if permanent.v4.is_token || crate::standard_cards_v1::copies_leave_its_card_open(state, id) {
        return None;
    }
    let activated = permanent.v4.animation_timestamp;
    candidates
        .filter(|&(_, timestamp)| timestamp > overridden_at && Some(timestamp) == activated)
        .max_by_key(|(_, timestamp)| *timestamp)
}

/// An animation without listed colors, such as Zoetic Glyph, leaves colors intact.
/// Compare the latest actual setting with creature Auras in layer 5, since
/// an activation already on the stack can resolve after an Aura attaches.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn animation_color_setting(state: &GameState, id: ObjectId) -> Option<(u8, u64)> {
    animation_candidates(state, id)?
        .filter_map(|(animation, timestamp)| {
            animation_color_mask(state, id, animation, timestamp).map(|mask| (mask, timestamp))
        })
        .max_by_key(|(_, timestamp)| *timestamp)
}

fn animation_candidates(
    state: &GameState,
    id: ObjectId,
) -> Option<impl Iterator<Item = (crate::card_def::AnimationDef, u64)> + '_> {
    if !cfg!(any(
        feature = "standard-magezero-fixtures",
        feature = "limited-fdn-fixtures"
    )) {
        return None;
    }
    let object = state.objects.try_get(id)?;
    if object.zone != Zone::Battlefield {
        return None;
    }
    let definition = CARD_DEFS.get(object.card_def as usize)?;
    if !definition.is_executable() {
        return None;
    }
    let own = own_animation(object).map(|(_, effect, timestamp)| (effect, timestamp));
    let host = Some(ObjectLinkV4 {
        object: id,
        zone_change_count: object.zone_change_count,
    });
    let attached = object.attachments.iter().filter_map(move |aura| {
        let source = state.objects.try_get(*aura)?;
        if source.zone != Zone::Battlefield || source.v4.attached_to != host {
            return None;
        }
        let def = CARD_DEFS.get(source.card_def as usize)?;
        // Which Aura this is comes before whether it has its abilities. The
        // second question can ask for the types of an attached land, so only a
        // real animation Aura gets that far.
        let AttachmentDef::AuraArtifactAnimation(animation) = def.attachment? else {
            return None;
        };
        if !def.is_executable() || !printed_abilities_active(state, *aura) {
            return None;
        }
        Some((animation, source.v4.layer_timestamp.unwrap_or(0)))
    });
    Some(own.into_iter().chain(attached))
}

/// Effective color mask of an active `CardDef::animation` at `timestamp`,
/// honoring any color-word change captured when the animating ability resolved
/// (Treetop Village, Ghitu Encampment, CR 611.2c).
pub(crate) fn animation_color_mask(
    state: &GameState,
    id: ObjectId,
    animation: crate::card_def::AnimationDef,
    timestamp: u64,
) -> Option<u8> {
    if animation.colors.is_empty() {
        return None;
    }
    if state
        .objects
        .try_get(id)
        .and_then(|object| object.v4.animation_timestamp)
        == Some(timestamp)
    {
        if let Some(mask) = crate::text_color_change_v1::animation_color_mask(state, id, timestamp)
        {
            return Some(mask);
        }
    }
    Some(crate::card_def::mana_colors_mask(animation.colors))
}

/// Layer 7b settings use timestamps. Characteristic-defining abilities (7a)
/// are consulted only when no setting applies.
pub(crate) fn base_power_toughness(state: &GameState, id: ObjectId) -> Option<(i16, i16)> {
    let object = state.objects.try_get(id)?;
    let mut settings = Vec::new();
    if crate::standard_cards_v1::kaito_is_creature(state, id) {
        settings.push((3, 4, object.v4.layer_timestamp.unwrap_or(0)));
    }
    if let Some((override_, timestamp)) = creature_override(state, id) {
        settings.push((override_.power, override_.toughness, timestamp));
    }
    if object.zone == Zone::Battlefield {
        if let Some((_, animation, timestamp)) = own_animation(object) {
            settings.push((animation.power, animation.toughness, timestamp));
        }
    }
    // Aura animation applies its base stats in layer 7b as well as making
    // its artifact host a creature in layer 4.
    if let Some((animation, timestamp)) = animation(state, id) {
        settings.push((animation.power, animation.toughness, timestamp));
    }
    if cfg!(feature = "eternal-fixtures") {
        // Oko, Thief of Crowns's Elks are 3/3.
        settings.extend(crate::eternal_e5a_v1::statics::base_power_toughness(
            state, id,
        ));
        // Opalescence's enchantment creatures (Premodern wave P1b).
        settings.extend(crate::eternal_premodern_p1b_v1::statics::base_power_toughness(state, id));
        // Life's 1/1 lands (Premodern wave P2c).
        settings.extend(crate::eternal_premodern_p2c_v1::statics::base_power_toughness(state, id));
        // Lurking Skirge's 3/2 (Premodern wave P3f).
        settings.extend(crate::eternal_premodern_p3f_v1::base_power_toughness(
            state, id,
        ));
        // Azure Beastbinder's 2/2 and Unable to Scream's 0/2 (wave S1e).
        settings.extend(crate::eternal_sideboard_s1e_v1::base_power_toughness(
            state, id,
        ));
        // Ghost Vacuum's 1/1 Spirits (wave S1g).
        settings.extend(crate::eternal_sideboard_s1g_v1::base_power_toughness(
            state, id,
        ));
        // Badgermole Cub's earthbent 0/0 lands (Vintage Cube wave C9a).
        settings.extend(crate::eternal_cube_c9a_v1::base_power_toughness(state, id));
        // Figure of Destiny, Figure of Fable, and Hexdrinker level bands
        // (Vintage Cube wave C9b).
        settings.extend(crate::eternal_cube_c9b_v1::base_power_toughness(state, id));
        // Nissa, Who Shakes the World's 0/0 Elemental lands (wave C9c).
        settings.extend(crate::eternal_cube_c9c_v1::base_power_toughness(state, id));
    }
    if object.zone == Zone::Battlefield {
        settings.extend(object.v4.temporary_base_pt_v1);
        settings.extend(
            object
                .v4
                .creature_upgrade
                .as_ref()
                .into_iter()
                .flat_map(|upgrade| {
                    upgrade
                        .base_stats
                        .into_iter()
                        .chain(upgrade.temporary_creature)
                }),
        );
    }
    settings
        .into_iter()
        .max_by_key(|setting| setting.2)
        .map(|(power, toughness, _)| (power, toughness))
}
