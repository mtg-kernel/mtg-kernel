//! Typed human projection. Each field is selected explicitly; no serde Value
//! tree, engine object, generic debug text, or raw transport reference crosses
//! this boundary. Handles are local to one prompt and never track hidden cards
//! from a previous prompt.

#[cfg(feature = "eternal-fixtures")]
pub(super) mod cube;

use super::HumanDecisionErrorV1 as Error;
use crate::engine::{CastMode, ChosenCreatureCostZoneV1, CostKind};
use crate::mana::ManaColor;
use crate::policy_observation_v6 as v6;
use crate::rl::*;
use crate::state::{CastMethodV4, Zone};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanDecisionV1 {
    pub schema: String,
    pub human_seat: PlayerSeatV1,
    pub prompt_seq: u64,
    pub state: HumanVisibleStateV1,
    pub actions: Vec<HumanLegalActionV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanLegalActionV1 {
    pub action_index: u32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanVisibleStateV1<E = HumanExtensionsV1> {
    pub public: HumanPublicProjectionV1,
    pub own_hand: Vec<HumanPrivateCardV1>,
    pub known_library_cards: [Vec<HumanKnownLibraryCardV1>; 2],
    pub known_hand_cards: [Vec<HumanPrivateCardV1>; 2],
    pub extensions: E,
    pub policy_context: HumanPolicyContextV1,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub known_face_down_cards: Vec<HumanFaceDownKnowledgeV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poison_counters: Option<[u16; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poison_prevention: Option<[bool; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creatures_attacked_this_turn: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ninja_emblems: Option<[u16; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restricted_mana: Option<[Vec<HumanRestrictedManaV1>; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanCardRefV1 {
    pub handle: String,
    pub name: String,
    pub owner: PlayerSeatV1,
    pub controller: PlayerSeatV1,
    pub zone: Zone,
}

// Only values already established by the current V6 observation may be used
// in labels. Canonical action references cannot silently invent visible rows.
#[derive(Clone)]
pub(super) struct Handles {
    rows: Vec<(CardStableRefV1, HumanCardRefV1)>,
    current_battlefield: Vec<CardStableRefV1>,
    effect_timestamps: Vec<u64>,
    departed_stack_targets: Vec<u64>,
}

impl Handles {
    fn new(observation: &v6::ObservationV6) -> Result<Self, Error> {
        Self::from_parts(
            &observation.projection,
            &observation.own_hand,
            &observation.known_hand_cards,
            &observation.known_library_cards,
            observation.extensions.decision_local_library.as_ref(),
        )
    }

    pub(super) fn from_parts(
        projection: &PublicObservationProjectionV5,
        own_hand: &[CardPrivateV1],
        known_hand_cards: &[Vec<CardPrivateV1>; 2],
        known_library_cards: &[Vec<KnownLibraryCardV4>; 2],
        search: Option<&v6::DecisionLocalLibraryV6>,
    ) -> Result<Self, Error> {
        let phased = projection.phased_out.iter().flatten().map(|row| &row.card);
        let mut effect_timestamps: Vec<_> = projection
            .surface
            .continuous_effects
            .iter()
            .filter(|effect| effect.duration != EffectDurationV2::WhileAttached)
            .map(|effect| effect.timestamp)
            .collect();
        for card in projection
            .surface
            .battlefield
            .iter()
            .flatten()
            .chain(projection.surface.graveyards.iter().flatten())
            .chain(projection.surface.exile.iter())
            .chain(phased.clone())
        {
            if let Some(upgrade) = &card.creature_upgrade {
                effect_timestamps.extend(
                    upgrade
                        .temporary_creature
                        .map(|(_, _, timestamp)| timestamp),
                );
                effect_timestamps
                    .extend(upgrade.suppressed_by.iter().map(|effect| effect.timestamp));
                effect_timestamps.extend(
                    upgrade
                        .creature_types
                        .as_ref()
                        .map(|(_, timestamp)| *timestamp),
                );
                effect_timestamps.extend(upgrade.base_stats.map(|(_, _, timestamp)| timestamp));
                effect_timestamps.extend(upgrade.color.map(|(_, timestamp)| timestamp));
                effect_timestamps.extend(
                    upgrade
                        .keyword_grants
                        .iter()
                        .map(|(_, timestamp)| *timestamp),
                );
                effect_timestamps.extend(
                    upgrade
                        .keyword_losses
                        .iter()
                        .map(|(_, timestamp)| *timestamp),
                );
                effect_timestamps.extend(upgrade.combat_impulse);
            }
        }
        effect_timestamps.sort_unstable();
        effect_timestamps.dedup();
        let mut handles = Self {
            rows: Vec::new(),
            current_battlefield: projection
                .surface
                .battlefield
                .iter()
                .flatten()
                .chain(phased.clone())
                .map(|card| card.stable.clone())
                .collect(),
            effect_timestamps,
            departed_stack_targets: Vec::new(),
        };
        // Register the complete visible zone inventory before attachments,
        // including forward references to a later battlefield row.
        for cards in &projection.surface.battlefield {
            for card in cards {
                handles.insert(&card.stable)?;
            }
        }
        for card in phased {
            handles.insert(&card.stable)?;
        }
        for cards in &projection.surface.graveyards {
            for card in cards {
                handles.insert(&card.stable)?;
            }
        }
        for card in &projection.surface.exile {
            handles.insert(&card.stable)?;
        }
        for card in own_hand {
            handles.insert(&card.stable)?;
        }
        for cards in known_hand_cards {
            for card in cards {
                handles.insert(&card.stable)?;
            }
        }
        for cards in known_library_cards {
            for card in cards {
                handles.insert(&card.card.stable)?;
            }
        }
        if let Some(search) = search {
            for card in &search.cards {
                handles.insert(&card.stable)?;
            }
        }
        Ok(handles)
    }

    pub(super) fn insert(&mut self, reference: &CardStableRefV1) -> Result<HumanCardRefV1, Error> {
        if let Some((_, visible)) = self.rows.iter().find(|(key, _)| key == reference) {
            return Ok(visible.clone());
        }
        let name = crate::card_def::CARD_DEFS
            .get(reference.card_db_id as usize)
            .ok_or(Error::InvalidVisibleReference)?
            .object_name
            .to_owned();
        let visible = HumanCardRefV1 {
            handle: format!("c{}", self.rows.len() + 1),
            name,
            owner: reference.owner,
            controller: reference.controller,
            zone: reference.zone,
        };
        self.rows.push((reference.clone(), visible.clone()));
        Ok(visible)
    }

    pub(super) fn get(&self, reference: &CardStableRefV1) -> Result<&HumanCardRefV1, Error> {
        self.rows
            .iter()
            .find(|(key, _)| key == reference)
            .map(|(_, visible)| visible)
            .ok_or(Error::InvalidVisibleReference)
    }

    pub(super) fn name(&self, reference: &CardStableRefV1) -> Result<String, Error> {
        let card = self.get(reference)?;
        Ok(format!("{} [{}]", card.name, card.handle))
    }

    pub(super) fn stack_target_label(
        &self,
        stack_item_id: u64,
        stack_index: Option<u32>,
    ) -> Result<String, Error> {
        if let Some(index) = stack_index {
            return Ok(format!("stack item #{}", u64::from(index) + 1));
        }
        self.departed_stack_targets
            .iter()
            .position(|id| *id == stack_item_id)
            .map(|index| format!("departed stack item #{}", index + 1))
            .ok_or(Error::InvalidVisibleReference)
    }

    fn attachment(&self, arena_id: u32) -> Result<HumanCardRefV1, Error> {
        let mut matches = self.rows.iter().filter(|(key, _)| {
            key.arena_id == arena_id
                && key.zone == Zone::Battlefield
                && self.current_battlefield.contains(key)
        });
        let visible = matches
            .next()
            .ok_or(Error::InvalidVisibleReference)?
            .1
            .clone();
        if matches.next().is_some() {
            return Err(Error::InvalidVisibleReference);
        }
        Ok(visible)
    }

    fn current_link(&self, link: crate::state::ObjectLinkV4) -> Option<HumanCardRefV1> {
        self.rows
            .iter()
            .find(|(key, _)| {
                key.arena_id == link.object.0
                    && key.zone_change_count == link.zone_change_count
                    && key.zone == Zone::Battlefield
                    && self.current_battlefield.contains(key)
            })
            .map(|(_, visible)| visible.clone())
    }

    fn timestamp_order(&self, timestamp: u64) -> Result<usize, Error> {
        self.effect_timestamps
            .binary_search(&timestamp)
            .map_err(|_| Error::InvalidVisibleReference)
    }

    fn canonicalize(&mut self, state: &HumanVisibleStateV1) -> Result<(), Error> {
        self.canonicalize_parts(state, BTreeMap::new())
    }

    fn canonicalize_pauper(
        &mut self,
        state: &HumanVisibleStateV1,
        observation: &v6::ObservationV6,
        grants: &[Option<CardStableRefV1>],
    ) -> Result<(), Error> {
        let mut roles = BTreeMap::<String, Vec<String>>::new();
        for (position, rod) in grants.iter().enumerate() {
            if let Some(rod) = rod {
                roles
                    .entry(self.get(rod)?.handle.clone())
                    .or_default()
                    .push(format!("grant for pending trigger {position}"));
            }
        }
        // Separate spells can grant precisely the same bonus to two copies
        // of a creature. Their relative effect order is public and survives
        // arena renaming, unlike the synthetic timestamps of Equipment.
        for effect in &state.public.continuous_effects {
            let Some(order) = effect.timestamp_order else {
                continue;
            };
            if let Some(source) = &effect.source {
                roles
                    .entry(source.handle.clone())
                    .or_default()
                    .push(format!("source of effect {order}"));
            }
            for target in &effect.affected_objects {
                roles
                    .entry(target.handle.clone())
                    .or_default()
                    .push(format!("target of effect {order}"));
            }
        }
        if state.public.object_relations.is_empty() {
            return self.canonicalize_parts(state, roles);
        }
        let mut public_roles = roles.clone();
        collect_roles(
            &serde_json::to_value(state).map_err(|_| Error::InvalidVisibleReference)?,
            &mut Vec::new(),
            &mut public_roles,
            &mut BTreeSet::new(),
        );
        let cards = state
            .public
            .battlefield
            .iter()
            .flatten()
            .chain(&state.public.exile)
            .map(|card| (card.stable.handle.as_str(), card))
            .collect::<BTreeMap<_, _>>();
        // A historical exile source can remain publicly named in its link
        // after leaving the battlefield. Never consult its live incarnation.
        let key = |reference: &HumanCardRefV1| {
            Ok::<_, Error>((
                without_handles(reference)?,
                cards
                    .get(reference.handle.as_str())
                    .map(without_handles)
                    .transpose()?,
                public_roles.get(&reference.handle),
            ))
        };

        // The public links in these decks form groups around one source.
        // A card with no link gets no role, so otherwise identical attached
        // and unattached cards (or occupied and empty sources) stay distinct.
        let mut groups = BTreeMap::new();
        let mut members = BTreeSet::new();
        for relation in &state.public.object_relations {
            let (kind, object, source) = match relation {
                HumanObjectRelationV1::AttachedTo {
                    object,
                    attached_to,
                } => {
                    if !cards
                        .get(attached_to.handle.as_str())
                        .is_some_and(|host| host.attachments.contains(object))
                    {
                        return Err(Error::InvalidVisibleReference);
                    }
                    ("attached", object, attached_to)
                }
                HumanObjectRelationV1::ExiledBy { object, exiled_by } => {
                    if object.zone != Zone::Exile {
                        return Err(Error::InvalidVisibleReference);
                    }
                    ("exiled", object, exiled_by)
                }
            };
            if !cards.contains_key(object.handle.as_str())
                || !members.insert(object.handle.as_str())
            {
                return Err(Error::InvalidVisibleReference);
            }
            let group = groups
                .entry(source.handle.as_str())
                .or_insert_with(|| (source, Vec::new()));
            group.1.push(((kind, key(object)?), object.handle.as_str()));
        }
        if groups.keys().any(|host| members.contains(host)) {
            // Keep the standard ambiguity checks for overlapping groups.
            return self.canonicalize_parts(state, roles);
        }
        // Ties are safe only if swapping the complete visible references
        // leaves the sorted public state unchanged, including pending rows.
        let check_swap = |exchanges: &[(&str, &str)]| {
            let mut swapped = self.clone();
            for (_, row) in &mut swapped.rows {
                for &(left, right) in exchanges {
                    if row.handle == left {
                        right.clone_into(&mut row.handle);
                    } else if row.handle == right {
                        left.clone_into(&mut row.handle);
                    }
                }
            }
            if project_state(observation, &mut swapped)? != *state {
                return Err(Error::UnsupportedPrompt);
            }
            Ok(())
        };
        let mut ordered = Vec::new();
        for (host, mut members) in groups.into_values() {
            members.sort_by(|a, b| a.0.cmp(&b.0));
            for pair in members.windows(2) {
                if pair[0].0 == pair[1].0 {
                    check_swap(&[(pair[0].1, pair[1].1)])?;
                }
            }
            let (keys, mut handles): (Vec<_>, Vec<_>) = members.into_iter().unzip();
            handles.push(host.handle.as_str());
            ordered.push(((key(host)?, keys), handles));
        }
        ordered.sort_by(|a, b| a.0.cmp(&b.0));
        for pair in ordered.windows(2) {
            if pair[0].0 == pair[1].0 {
                let swaps = pair[0]
                    .1
                    .iter()
                    .copied()
                    .zip(pair[1].1.iter().copied())
                    .collect::<Vec<_>>();
                check_swap(&swaps)?;
            }
        }
        for (rank, (_, handles)) in ordered.into_iter().enumerate() {
            for (member, handle) in handles.into_iter().enumerate() {
                roles
                    .entry(handle.to_owned())
                    .or_default()
                    .push(format!("relation group {rank} member {member}"));
            }
        }
        self.canonicalize_parts(state, roles)
    }

    pub(super) fn canonicalize_parts<E: Serialize>(
        &mut self,
        state: &HumanVisibleStateV1<E>,
        unary_traits: BTreeMap<String, Vec<String>>,
    ) -> Result<(), Error> {
        self.canonicalize_parts_with_prepared(state, unary_traits, &())
    }

    pub(super) fn canonicalize_parts_with_prepared<E: Serialize, P: Serialize>(
        &mut self,
        state: &HumanVisibleStateV1<E>,
        unary_traits: BTreeMap<String, Vec<String>>,
        prepared: &P,
    ) -> Result<(), Error> {
        self.order_handles(state, unary_traits, prepared, false)
    }

    fn order_handles<E: Serialize, P: Serialize>(
        &mut self,
        state: &HumanVisibleStateV1<E>,
        mut unary_traits: BTreeMap<String, Vec<String>>,
        prepared: &P,
        cube: bool,
    ) -> Result<(), Error> {
        // This JSON is produced solely from the explicit safe DTO above.
        // It is used internally to order safe fields, never to sanitize an
        // arbitrary engine or V6 serialization.
        let safe = serde_json::to_value(state).map_err(|_| Error::InvalidVisibleReference)?;
        let mut roles = BTreeMap::<String, Vec<String>>::new();
        let mut graph_refs = BTreeSet::<String>::new();
        collect_roles(&safe, &mut Vec::new(), &mut roles, &mut graph_refs);
        // Only an explicitly typed safe Prepared DTO enters here. Ordered
        // occurrence and payment roles participate before canonical handles.
        let prepared =
            serde_json::to_value(prepared).map_err(|_| Error::InvalidVisibleReference)?;
        collect_roles(
            &prepared,
            &mut vec!["prepared".into()],
            &mut roles,
            &mut graph_refs,
        );
        let mut attributes = BTreeMap::<String, String>::new();
        for cards in state
            .public
            .battlefield
            .iter()
            .chain(state.public.graveyards.iter())
        {
            for card in cards {
                attributes.insert(card.stable.handle.clone(), without_handles(card)?);
                if !card.attachments.is_empty() {
                    graph_refs.insert(card.stable.handle.clone());
                }
            }
        }
        for card in state
            .public
            .exile
            .iter()
            .chain(state.public.phased_out.iter().flatten().map(|p| &p.card))
        {
            attributes.insert(card.stable.handle.clone(), without_handles(card)?);
            if !card.attachments.is_empty() {
                graph_refs.insert(card.stable.handle.clone());
            }
        }
        // An exile permission describes one card, including its public expiry.
        // Treat it as a unary attribute so an expired impulse card and a new
        // same-name impulse card remain distinguishable without arena order.
        let mut permissions = BTreeMap::<String, Vec<String>>::new();
        for permission in &state.public.exile_play_permissions {
            permissions
                .entry(permission.object.handle.clone())
                .or_default()
                .push(without_handles(permission)?);
        }
        for values in permissions.values_mut() {
            values.sort();
        }
        let knowledge: BTreeMap<_, _> = state
            .known_face_down_cards
            .iter()
            .map(|card| (card.object.handle.clone(), card.name.clone()))
            .collect();
        let mut keyed = Vec::with_capacity(self.rows.len());
        for (reference, visible) in self.rows.drain(..) {
            let mut visible_roles = roles.remove(&visible.handle).unwrap_or_default();
            visible_roles.sort();
            let key = (
                without_handles(&visible)?,
                attributes.remove(&visible.handle),
                permissions.remove(&visible.handle).unwrap_or_default(),
                unary_traits.remove(&visible.handle).unwrap_or_default(),
                knowledge.get(&visible.handle),
                visible_roles,
            );
            keyed.push((
                key,
                graph_refs.contains(&visible.handle),
                reference,
                visible,
            ));
        }
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        for pair in keyed.windows(2) {
            // Cube keeps the stable sort's public registration order on ties.
            if !cube
                && pair[0].0 == pair[1].0
                && (pair[0].1 || pair[1].1)
                && !interchangeable_effect_targets(state, &pair[0].3.handle, &pair[1].3.handle)
            {
                // Equal membership in every unordered effect set permits
                // swapping truly equivalent team-pumped tokens. Other tied
                // reference graphs still need a fuller canonicalizer; never
                // choose a hidden arena tie-break for those graphs.
                return Err(Error::UnsupportedPrompt);
            }
        }
        for (index, (_, _, reference, mut visible)) in keyed.into_iter().enumerate() {
            visible.handle = format!("c{}", index + 1);
            self.rows.push((reference, visible));
        }
        Ok(())
    }
}

fn interchangeable_effect_targets<E>(
    state: &HumanVisibleStateV1<E>,
    left: &str,
    right: &str,
) -> bool {
    let is_pair = |card: &HumanCardRefV1| card.handle == left || card.handle == right;
    for card in state
        .public
        .battlefield
        .iter()
        .chain(state.public.graveyards.iter())
        .flatten()
        .chain(state.public.exile.iter())
    {
        if (is_pair(&card.stable) && !card.attachments.is_empty())
            || card.attachments.iter().any(&is_pair)
            || card
                .characteristics
                .legend_return_sources
                .as_ref()
                .is_some_and(|sources| sources.iter().any(&is_pair))
            || card.creature_upgrade.as_ref().is_some_and(|upgrade| {
                upgrade
                    .suppressed_by
                    .iter()
                    .any(|effect| effect.source.as_ref().is_some_and(&is_pair))
                    || upgrade
                        .combat_impulse_source
                        .as_ref()
                        .is_some_and(|source| {
                            is_pair(&source.source)
                                || source.attached_to.as_ref().is_some_and(&is_pair)
                        })
                    || upgrade.combat_impulse_donor.as_ref().is_some_and(|source| {
                        is_pair(&source.source) || source.attached_to.as_ref().is_some_and(&is_pair)
                    })
            })
        {
            return false;
        }
    }
    for relation in &state.public.object_relations {
        let references = match relation {
            HumanObjectRelationV1::AttachedTo {
                object,
                attached_to,
            } => [object, attached_to],
            HumanObjectRelationV1::ExiledBy { object, exiled_by } => [object, exiled_by],
        };
        if references.into_iter().any(&is_pair) {
            return false;
        }
    }
    for effect in &state.public.continuous_effects {
        if effect.source.as_ref().is_some_and(&is_pair) {
            return false;
        }
        let membership = |handle: &str| {
            effect
                .affected_objects
                .iter()
                .filter(|card| card.handle == handle)
                .count()
        };
        if membership(left) != membership(right) {
            return false;
        }
    }
    // The existing key already proves equal card attributes, unary exile
    // permissions, and every ordered reference role. Equal set membership
    // above makes each adjacent swap leave the complete visible state intact.
    true
}

pub(super) fn without_handles<T: Serialize>(value: &T) -> Result<String, Error> {
    fn remove(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(object) => {
                object.remove("handle");
                for value in object.values_mut() {
                    remove(value);
                }
                if let Some(serde_json::Value::Array(attachments)) = object.get_mut("attachments") {
                    attachments.sort_by_cached_key(serde_json::Value::to_string);
                }
            }
            serde_json::Value::Array(array) => {
                for value in array {
                    remove(value);
                }
            }
            _ => {}
        }
    }
    let mut value = serde_json::to_value(value).map_err(|_| Error::InvalidVisibleReference)?;
    remove(&mut value);
    Ok(value.to_string())
}

fn collect_roles(
    value: &serde_json::Value,
    path: &mut Vec<String>,
    roles: &mut BTreeMap<String, Vec<String>>,
    graph: &mut BTreeSet<String>,
) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(handle) = object.get("handle").and_then(serde_json::Value::as_str) {
                let location = path.join(".");
                let inventory = location.starts_with("prepared.drake.battlefield.")
                    || location.starts_with("prepared.spinner.current.")
                    || location.starts_with("prepared.quandary.current.")
                    || location.starts_with("prepared.phoenix.current.")
                    || location.starts_with("public.battlefield.")
                    || location.starts_with("public.exile.")
                    || location.starts_with("own_hand.")
                    || location.starts_with("known_hand_cards.")
                    || location.starts_with("known_face_down_cards.")
                    || location.starts_with("extensions.decision_local_library.cards.");
                let unordered_graph = location.starts_with("public.object_relations.")
                    || location.starts_with("public.continuous_effects.")
                    || location.contains(".attachments.")
                    || location.contains(".legend_return_sources.")
                    || location.contains(".creature_upgrade.suppressed_by.")
                    || location.contains(".combat_impulse_source.")
                    || location.contains(".combat_impulse_donor.");
                let unary_permission = location.starts_with("public.exile_play_permissions.")
                    || location.starts_with("extensions.ward_life_card_traits.");
                if unordered_graph {
                    graph.insert(handle.to_owned());
                }
                if !inventory && !unordered_graph && !unary_permission {
                    let role = if let Some((prefix, _)) = location.split_once(".legal_targets.") {
                        format!("{prefix}.legal_targets")
                    } else if let Some((prefix, _)) =
                        location.split_once(".unordered_selected_targets.")
                    {
                        format!("{prefix}.selected_targets")
                    } else if let Some((prefix, _)) = location.split_once(".remaining_choices.") {
                        format!("{prefix}.remaining_choices")
                    } else {
                        location
                    };
                    roles.entry(handle.to_owned()).or_default().push(role);
                }
                return;
            }
            for (key, child) in object {
                let key = if key == "selected_targets"
                    && object.get("ordered").and_then(serde_json::Value::as_bool) == Some(false)
                {
                    "unordered_selected_targets".to_owned()
                } else {
                    key.clone()
                };
                path.push(key);
                collect_roles(child, path, roles, graph);
                path.pop();
            }
        }
        serde_json::Value::Array(array) => {
            for (index, child) in array.iter().enumerate() {
                path.push(index.to_string());
                collect_roles(child, path, roles, graph);
                path.pop();
            }
        }
        _ => {}
    }
}

pub(super) fn sort_visible<T: Serialize>(values: &mut [T]) {
    // Serialization of these concrete DTOs is infallible; choosing no output
    // is preferable to putting a hidden reference into a sort key.
    values.sort_by_cached_key(|value| serde_json::to_string(value).expect("human DTO serializes"));
}

#[cfg(all(test, feature = "eternal-fixtures"))]
pub(crate) fn cube_state_for_test(view: &v6::ObservationV6) -> HumanVisibleStateV1 {
    let mut handles = Handles::new(view).unwrap();
    let initial = project_state(view, &mut handles).unwrap();
    handles
        .order_handles(&initial, BTreeMap::new(), &(), true)
        .unwrap();
    project_state(view, &mut handles).unwrap()
}

fn project_state(
    observation: &v6::ObservationV6,
    handles: &mut Handles,
) -> Result<HumanVisibleStateV1, Error> {
    project_state_parts(
        &observation.projection,
        &observation.own_hand,
        &observation.known_library_cards,
        &observation.known_hand_cards,
        &observation.known_face_down_cards,
        |handles| observation.extensions.project(handles),
        handles,
    )
}

pub(super) fn project_state_parts(
    projection: &PublicObservationProjectionV5,
    own_hand: &[CardPrivateV1],
    known_library_cards: &[Vec<KnownLibraryCardV4>; 2],
    known_hand_cards: &[Vec<CardPrivateV1>; 2],
    known_face_down_cards: &[FaceDownCardKnowledgeV1],
    extensions: impl FnOnce(&mut Handles) -> Result<HumanExtensionsV1, Error>,
    handles: &mut Handles,
) -> Result<HumanVisibleStateV1, Error> {
    let mut state = HumanVisibleStateV1 {
        public: projection.project(handles)?,
        own_hand: own_hand.project(handles)?,
        known_library_cards: known_library_cards.project(handles)?,
        known_hand_cards: known_hand_cards.project(handles)?,
        extensions: extensions(handles)?,
        policy_context: projection.policy_surface_context.project(handles)?,
        known_face_down_cards: known_face_down_cards.project(handles)?,
        poison_counters: projection.poison_counters,
        poison_prevention: projection.poison_prevention,
        creatures_attacked_this_turn: projection.creatures_attacked_this_turn,
        ninja_emblems: projection.ninja_emblems,
        restricted_mana: projection.restricted_mana.project(handles)?,
    };
    for cards in &mut state.public.battlefield {
        sort_visible(cards);
    }
    for cards in state
        .public
        .battlefield
        .iter_mut()
        .chain(state.public.graveyards.iter_mut())
    {
        for card in cards {
            sort_visible(&mut card.attachments);
        }
    }
    for row in state.public.phased_out.iter_mut().flatten() {
        sort_visible(&mut row.card.attachments);
    }
    for card in &mut state.public.exile {
        sort_visible(&mut card.attachments);
    }
    sort_visible(&mut state.public.exile);
    sort_visible(&mut state.own_hand);
    sort_visible(&mut state.known_face_down_cards);
    if let Some(pools) = &mut state.restricted_mana {
        for pool in pools {
            sort_visible(pool);
        }
    }
    for cards in &mut state.known_hand_cards {
        sort_visible(cards);
    }
    for cards in &mut state.known_library_cards {
        cards.sort_by_key(|card| card.position);
    }
    if let Some(search) = &mut state.extensions.decision_local_library {
        sort_visible(&mut search.cards);
    }
    sort_visible(&mut state.public.object_relations);
    sort_visible(&mut state.public.exile_play_permissions);
    if let Some(discard) = &mut state.public.surface_context.private_discard {
        sort_visible(&mut discard.remaining_choices);
    }
    if let Some(HumanEffectChoiceV1::Targets {
        legal_targets,
        selected_targets,
        ordered,
        ..
    }) = state
        .public
        .engine_context
        .pending_effect
        .as_mut()
        .and_then(|pending| pending.choice.as_mut())
    {
        sort_visible(legal_targets);
        if !*ordered {
            sort_visible(selected_targets);
        }
    }
    for effect in &mut state.public.continuous_effects {
        sort_visible(&mut effect.affected_objects);
        sort_visible(&mut effect.affected_players);
    }
    state
        .public
        .continuous_effects
        .sort_by_cached_key(|effect| {
            (
                effect.timestamp_order,
                serde_json::to_string(effect).expect("human effect serializes"),
            )
        });
    Ok(state)
}

pub(super) trait Project {
    type Output;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error>;
}

macro_rules! leaf {
    ($($ty:ty),* $(,)?) => {$(
        impl Project for $ty {
            type Output = Self;
            fn project(&self, _: &mut Handles) -> Result<Self, Error> { Ok(self.clone()) }
        }
    )*};
}
leaf!(
    bool,
    u8,
    u16,
    u32,
    usize,
    i16,
    i32,
    PlayerSeatV1,
    Zone,
    ManaColor,
    CountersV1,
    CardTypeFlagsV2,
    KeywordFlagsV2,
    EffectiveIdentityV1,
    crate::standard_legends_v1::LegendCharacteristicsV1,
    crate::card_def::ManaSpendRestrictionDef,
    crate::engine::FreeCastV1,
    AbilityUsePublicV4,
    GoadPublicV4,
    PlayerStatusV1,
    StackItemKindV2,
    EffectDurationV2,
    PlayOrCastV2,
    PlayPermissionExpiryV2,
    EngineDecisionStageV2,
    SurfaceDecisionStageV2,
    crate::policy_surface_v5::PolicySurfaceStageV5,
    CastMode,
    CastMethodV4,
    DiscardResumeSemanticV2,
    SpellCopyStageV2,
    TargetSelectionPurposeV4,
    BooleanChoicePurposeV4,
    PendingTriggerKindV2,
    CostKind,
    ChosenCreatureCostZoneV1,
    v6::HistoricalSourceContextV6,
    v6::WardPaymentV6,
    v6::QueuedWardPaymentV6,
    ZoneIndependentStepV1
);

impl<T: Project> Project for Vec<T> {
    type Output = Vec<T::Output>;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        self.as_slice().project(handles)
    }
}
impl<T: Project> Project for [T] {
    type Output = Vec<T::Output>;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        self.iter().map(|value| value.project(handles)).collect()
    }
}
impl<T: Project> Project for Option<T> {
    type Output = Option<T::Output>;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        self.as_ref()
            .map(|value| value.project(handles))
            .transpose()
    }
}
impl<T: Project, const N: usize> Project for [T; N] {
    type Output = [T::Output; N];
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        self.iter()
            .map(|value| value.project(handles))
            .collect::<Result<Vec<_>, _>>()?
            .try_into()
            .map_err(|_| Error::InvalidVisibleReference)
    }
}
impl<A: Project, B: Project> Project for (A, B) {
    type Output = (A::Output, B::Output);
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        Ok((self.0.project(handles)?, self.1.project(handles)?))
    }
}
impl Project for CardStableRefV1 {
    type Output = HumanCardRefV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        handles.insert(self)
    }
}

// Explicit field lists make additions to privileged source records opt-in.
// The macro changes only reference-bearing types, never their game meaning.
macro_rules! record {
    ($output:ident, $input:ty, {$($(#[$attr:meta])* $field:ident: $ty:ty),* $(,)?}) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        pub struct $output { $($(#[$attr])* pub $field: $ty),* }
        impl Project for $input {
            type Output = $output;
            fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
                Ok($output { $($field: self.$field.project(handles)?),* })
            }
        }
    };
}

mod standard;
pub use standard::*;

record!(HumanPrivateCardV1, CardPrivateV1, { stable: HumanCardRefV1 });
record!(HumanKnownLibraryCardV1, KnownLibraryCardV4, { position: u32, card: HumanPrivateCardV1 });

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanPublicCardV1 {
    pub stable: HumanCardRefV1,
    pub tapped: bool,
    pub summoning_sick: bool,
    pub damage: u16,
    pub counters: CountersV1,
    pub attachments: Vec<HumanCardRefV1>,
    pub plotted_turn: Option<u32>,
    pub is_token: bool,
    pub face_index: u8,
    pub chosen_color: Option<ManaColor>,
    pub entered_battlefield_turn: Option<u32>,
    pub ability_uses_this_turn: Vec<AbilityUsePublicV4>,
    pub skip_next_untap: bool,
    pub goaded_by: Vec<GoadPublicV4>,
    pub characteristics: HumanCardCharacteristicsV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creature_upgrade: Option<HumanCreatureUpgradeV1>,
}
impl Project for CardPublicV2 {
    type Output = HumanPublicCardV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        Ok(HumanPublicCardV1 {
            stable: self.stable.project(handles)?,
            tapped: self.tapped,
            summoning_sick: self.summoning_sick,
            damage: self.damage,
            counters: self.counters.clone(),
            attachments: self
                .attachments
                .iter()
                .map(|id| handles.attachment(*id))
                .collect::<Result<_, _>>()?,
            plotted_turn: self.plotted_turn,
            is_token: self.is_token,
            face_index: self.face_index,
            chosen_color: self.chosen_color,
            entered_battlefield_turn: self.entered_battlefield_turn,
            ability_uses_this_turn: self.ability_uses_this_turn.clone(),
            skip_next_untap: self.skip_next_untap,
            goaded_by: self.goaded_by.clone(),
            characteristics: self.characteristics.project(handles)?,
            creature_upgrade: self.creature_upgrade.project(handles)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "target_kind", rename_all = "snake_case")]
pub enum HumanTargetV1 {
    Player {
        player: PlayerSeatV1,
    },
    Object {
        object: HumanCardRefV1,
    },
    StackItem {
        stack_handle: String,
        stack_index: Option<u32>,
        source: HumanCardRefV1,
        controller: PlayerSeatV1,
        kind: StackItemKindV2,
    },
}
impl Project for TargetRefV1 {
    type Output = HumanTargetV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        Ok(match self {
            Self::Player { player } => HumanTargetV1::Player { player: *player },
            Self::Object { object } => HumanTargetV1::Object {
                object: object.project(handles)?,
            },
            Self::StackItem {
                stack_item_id,
                stack_index,
                source,
                controller,
                kind,
            } => {
                if stack_index.is_none() && !handles.departed_stack_targets.contains(stack_item_id)
                {
                    handles.departed_stack_targets.push(*stack_item_id);
                }
                HumanTargetV1::StackItem {
                    stack_handle: handles.stack_target_label(*stack_item_id, *stack_index)?,
                    stack_index: *stack_index,
                    source: source.project(handles)?,
                    controller: *controller,
                    kind: *kind,
                }
            }
        })
    }
}
record!(HumanStackItemV1, StackItemPublicV2, {
    stack_index: u32, source: HumanCardRefV1, controller: PlayerSeatV1,
    targets: Vec<HumanTargetV1>, stack_item_kind: StackItemKindV2,
    is_copy: bool, is_flashback: bool, mode_chosen: u8, madness_offer: bool,
    kicked: bool, cast_method: Option<CastMethodV4>, face_index: u8, x_value: u16,
    paid_cost_refs: Vec<HumanCardRefV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    counter_distribution: Option<HumanCounterDistributionV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    counter_transfer: Option<HumanCounterTransferV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    granted_ability: Option<(HumanCardRefV1, u16)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thornscape_kickers_v1: Option<u8>,
});
record!(HumanCombatV1, CombatStatePublicV2, {
    attackers_declared: bool, blockers_declared: bool,
    ordered_attackers: Vec<HumanCardRefV1>,
    attacker_to_ordered_blockers: Vec<(HumanCardRefV1, Vec<HumanCardRefV1>)>,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanContinuousEffectV1 {
    pub source: Option<HumanCardRefV1>,
    pub controller: Option<PlayerSeatV1>,
    pub affected_objects: Vec<HumanCardRefV1>,
    pub affected_players: Vec<PlayerSeatV1>,
    pub global: bool,
    pub layers: u8,
    /// Relative chronology only. WhileAttached equipment rows have no
    /// chronology: their producer timestamp is synthesized from arena identity
    /// (rl.rs::continuous_effects_public_v2), so even ranking it would leak.
    /// Their current additive modifiers and attachment relation remain visible.
    pub timestamp_order: Option<usize>,
    pub duration: EffectDurationV2,
    pub power_delta: i32,
    pub toughness_delta: i32,
    pub grants_haste: bool,
    pub set_power: Option<i32>,
    pub set_toughness: Option<i32>,
    pub add_color_mask: u8,
    pub remove_color_mask: u8,
    pub add_subtype_ids: Vec<u16>,
    pub remove_subtype_ids: Vec<u16>,
    pub add_keyword_mask: u32,
    pub remove_keyword_mask: u32,
    pub ward_generic_delta: i16,
    pub minimum_blockers: Option<u8>,
    pub add_landwalk_mask: u8,
    pub remove_landwalk_mask: u8,
    pub prevent_damage_from_color_mask: u8,
    pub damage_cannot_be_prevented: bool,
}
impl Project for ContinuousEffectPublicV2 {
    type Output = HumanContinuousEffectV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        Ok(HumanContinuousEffectV1 {
            source: self.source.project(handles)?,
            controller: self.controller,
            affected_objects: self.affected_objects.project(handles)?,
            affected_players: self.affected_players.clone(),
            global: self.global,
            layers: self.layers,
            timestamp_order: if self.duration == EffectDurationV2::WhileAttached {
                None
            } else {
                Some(
                    handles
                        .effect_timestamps
                        .binary_search(&self.timestamp)
                        .map_err(|_| Error::InvalidVisibleReference)?,
                )
            },
            duration: self.duration,
            power_delta: self.power_delta,
            toughness_delta: self.toughness_delta,
            grants_haste: self.grants_haste,
            set_power: self.set_power,
            set_toughness: self.set_toughness,
            add_color_mask: self.add_color_mask,
            remove_color_mask: self.remove_color_mask,
            add_subtype_ids: self.add_subtype_ids.clone(),
            remove_subtype_ids: self.remove_subtype_ids.clone(),
            add_keyword_mask: self.add_keyword_mask,
            remove_keyword_mask: self.remove_keyword_mask,
            ward_generic_delta: self.ward_generic_delta,
            minimum_blockers: self.minimum_blockers,
            add_landwalk_mask: self.add_landwalk_mask,
            remove_landwalk_mask: self.remove_landwalk_mask,
            prevent_damage_from_color_mask: self.prevent_damage_from_color_mask,
            damage_cannot_be_prevented: self.damage_cannot_be_prevented,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "relation_kind", rename_all = "snake_case")]
pub enum HumanObjectRelationV1 {
    AttachedTo {
        object: HumanCardRefV1,
        attached_to: HumanCardRefV1,
    },
    ExiledBy {
        object: HumanCardRefV1,
        exiled_by: HumanCardRefV1,
    },
}
impl Project for ObjectRelationPublicV4 {
    type Output = HumanObjectRelationV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        Ok(match self {
            Self::AttachedTo {
                object,
                attached_to,
            } => HumanObjectRelationV1::AttachedTo {
                object: object.project(handles)?,
                attached_to: attached_to.project(handles)?,
            },
            Self::ExiledBy { object, exiled_by } => HumanObjectRelationV1::ExiledBy {
                object: object.project(handles)?,
                exiled_by: exiled_by.project(handles)?,
            },
        })
    }
}
// zone_change_generation is private incarnation authority, not a human field.
record!(HumanExilePermissionV1, ExilePlayPermissionPublicV2, {
    object: HumanCardRefV1, holder: PlayerSeatV1,
    play_or_cast: PlayOrCastV2, expiry: PlayPermissionExpiryV2,
    #[serde(skip_serializing_if = "crate::engine::FreeCastV1::is_false")]
    without_mana_cost: crate::engine::FreeCastV1,
});

record!(HumanPendingCastV1, PendingCastSemanticV2, {
    source: Option<HumanCardRefV1>, controller: PlayerSeatV1,
    chosen_targets: Vec<HumanTargetV1>, is_flashback: bool, cast_mode: Option<CastMode>,
    additional_cost_discarded: Option<Vec<HumanCardRefV1>>, mode_chosen: Option<u8>,
    origin_zone: Zone, sacrifice_chosen: Vec<HumanCardRefV1>, kicked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thornscape_white_kicker_v1: Option<bool>,
});
record!(HumanPendingActivationV1, PendingActivationSemanticV2, {
    source: Option<HumanCardRefV1>, controller: PlayerSeatV1, ability_index: u8,
    chosen_targets: Vec<HumanTargetV1>, cost_discard_paid: Option<Vec<HumanCardRefV1>>,
    object_cost_chosen: Vec<HumanCardRefV1>,
    #[serde(skip_serializing_if = "crate::engine::bool_is_false")]
    crew_finished: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    loyalty_x: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    granted_ability: Option<(HumanCardRefV1, u16)>,
});
record!(HumanPendingDiscardV1, PendingDiscardSemanticV2, {
    player: PlayerSeatV1, count: u32, resume_stage: DiscardResumeSemanticV2,
    resume_source: Option<HumanCardRefV1>,
});
record!(HumanPendingOptionalCostV1, PendingOptionalCostSemanticV2, {
    player: PlayerSeatV1, source: Option<HumanCardRefV1>, discard_cards: u8,
    sacrifice_lands: u8, discard_payable: bool, sacrifice_payable: bool,
    spell_resume_source: Option<HumanCardRefV1>, spell_resume_zone: Option<Zone>,
});
record!(HumanPendingOptionalSacrificeV1, PendingOptionalCostSacrificeSemanticV2, {
    player: PlayerSeatV1, source: Option<HumanCardRefV1>, remaining: u8,
    chosen: Vec<HumanCardRefV1>, spell_resume_source: Option<HumanCardRefV1>, spell_resume_zone: Option<Zone>,
});
record!(HumanPendingSpellCopyV1, PendingSpellCopySemanticV2, {
    parent: Option<HumanCardRefV1>, player: PlayerSeatV1, inherited_target: HumanTargetV1,
    stage: SpellCopyStageV2, copy: Option<HumanCardRefV1>,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "choice_kind", rename_all = "snake_case")]
pub enum HumanEffectChoiceV1 {
    Options {
        player: PlayerSeatV1,
        option_count: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        creature_options: Option<Vec<String>>,
    },
    Targets {
        player: PlayerSeatV1,
        selected_targets: Vec<HumanTargetV1>,
        legal_targets: Vec<HumanTargetV1>,
        min_targets: u16,
        max_targets: u16,
        can_finish: bool,
        ordered: bool,
        purpose: TargetSelectionPurposeV4,
    },
    Color {
        player: PlayerSeatV1,
        legal_colors: Vec<ManaColor>,
    },
    Number {
        player: PlayerSeatV1,
        minimum: i32,
        maximum: i32,
    },
    Boolean {
        player: PlayerSeatV1,
        default: Option<bool>,
        purpose: BooleanChoicePurposeV4,
    },
}
impl Project for PendingEffectChoiceSemanticV4 {
    type Output = HumanEffectChoiceV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        Ok(match self {
            Self::Options {
                player,
                option_count,
                creature_options,
                ..
            } => HumanEffectChoiceV1::Options {
                player: *player,
                option_count: *option_count,
                creature_options: creature_options
                    .as_ref()
                    .map(|options| options.iter().map(|option| option.label()).collect()),
            },
            Self::Targets {
                player,
                selected_targets,
                legal_targets,
                min_targets,
                max_targets,
                can_finish,
                ordered,
                purpose,
                ..
            } => HumanEffectChoiceV1::Targets {
                player: *player,
                selected_targets: selected_targets.project(handles)?,
                legal_targets: legal_targets.project(handles)?,
                min_targets: *min_targets,
                max_targets: *max_targets,
                can_finish: *can_finish,
                ordered: *ordered,
                purpose: *purpose,
            },
            Self::Color {
                player,
                legal_colors,
                ..
            } => HumanEffectChoiceV1::Color {
                player: *player,
                legal_colors: legal_colors.clone(),
            },
            Self::Number {
                player,
                minimum,
                maximum,
                ..
            } => HumanEffectChoiceV1::Number {
                player: *player,
                minimum: *minimum,
                maximum: *maximum,
            },
            Self::Boolean {
                player,
                default,
                purpose,
                ..
            } => HumanEffectChoiceV1::Boolean {
                player: *player,
                default: *default,
                purpose: *purpose,
            },
        })
    }
}
record!(HumanPendingEffectV1, PendingEffectSemanticV4, {
    source: Option<HumanCardRefV1>, controller: PlayerSeatV1, choice: Option<HumanEffectChoiceV1>,
});
record!(HumanPendingTriggerV1, PendingTriggerSemanticV2, {
    source: Option<HumanCardRefV1>, controller: PlayerSeatV1, trigger_kind: PendingTriggerKindV2, kicked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    counter_distribution: Option<HumanCounterDistributionV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    counter_transfer: Option<HumanCounterTransferV1>,
});
record!(HumanEngineContextV1, EngineContextV2, {
    current_stage: EngineDecisionStageV2,
    pending_cast: Option<HumanPendingCastV1>, pending_activation: Option<HumanPendingActivationV1>,
    pending_discard: Option<HumanPendingDiscardV1>, pending_optional_cost: Option<HumanPendingOptionalCostV1>,
    pending_optional_cost_sacrifice: Option<HumanPendingOptionalSacrificeV1>,
    pending_spell_copy: Option<HumanPendingSpellCopyV1>, pending_effect: Option<HumanPendingEffectV1>,
    pending_triggers: Vec<HumanPendingTriggerV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_legend_rule: Option<Vec<HumanLegendGroupV1>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    planeswalkers: Option<Vec<HumanPlaneswalkerV1>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    combat_damage_prevention: Option<Vec<HumanCombatPreventionV1>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wide_plus_one_counters: Option<Vec<HumanWidePlusOneCountersV1>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wide_marked_damage: Option<Vec<HumanWideMarkedDamageV1>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trigger_uses: Option<Vec<HumanTriggerUseV1>>,
});
record!(HumanPrivateBlockersV1, PrivateBlockersContextV2, {
    current_attacker: Option<HumanCardRefV1>, accumulated: Vec<(HumanCardRefV1, HumanCardRefV1)>,
    remaining: Vec<(HumanCardRefV1, Vec<HumanCardRefV1>)>,
});
record!(HumanPrivateDiscardV1, PrivateDiscardContextV2, {
    chosen: Vec<HumanCardRefV1>, remaining_choices: Vec<HumanCardRefV1>, remaining_needed: u32,
});
record!(HumanPrivateOptionalCostV1, PrivateOptionalCostContextV2, {
    discard_payable: bool, sacrifice_payable: bool, stage: SurfaceDecisionStageV2,
});
record!(HumanSurfaceContextV1, HarnessSurfaceContextV2, {
    current_stage: SurfaceDecisionStageV2, madness_cast_reprompt_source: Option<HumanCardRefV1>,
    private_blockers: Option<HumanPrivateBlockersV1>, private_discard: Option<HumanPrivateDiscardV1>,
    private_optional_cost: Option<HumanPrivateOptionalCostV1>,
});
record!(HumanCombatSelectionV1, PrivateCombatSelectionV5, {
    attacker: Option<HumanCardRefV1>, candidate_index: u32, candidate_count: u32,
    selected: Vec<HumanCardRefV1>, current_candidate: HumanCardRefV1,
    remaining_after_current: Vec<HumanCardRefV1>,
});
record!(HumanPolicyContextV1, PolicySurfaceContextV5, {
    current_stage: crate::policy_surface_v5::PolicySurfaceStageV5,
    private_combat_selection: Option<HumanCombatSelectionV1>,
});
record!(HumanPhasedOutPermanentV1, PublicPhasedOutPermanentV1, {
    card: HumanPublicCardV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    phased_out_with: Option<HumanCardRefV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phases_in_attached_to: Option<HumanCardRefV1>,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanPublicProjectionV1 {
    pub turn: u32,
    pub phase: ZoneIndependentStepV1,
    pub active_player: PlayerSeatV1,
    pub priority_player: PlayerSeatV1,
    pub initiative: Option<PlayerSeatV1>,
    pub life_totals: [i32; 2],
    pub mana_pools: [[u8; 6]; 2],
    pub hand_counts: [usize; 2],
    pub library_counts: [usize; 2],
    pub player_status: [PlayerStatusV1; 2],
    pub battlefield: [Vec<HumanPublicCardV1>; 2],
    pub graveyards: [Vec<HumanPublicCardV1>; 2],
    pub exile: Vec<HumanPublicCardV1>,
    pub stack: Vec<HumanStackItemV1>,
    pub combat: HumanCombatV1,
    pub continuous_effects: Vec<HumanContinuousEffectV1>,
    pub object_relations: Vec<HumanObjectRelationV1>,
    pub exile_play_permissions: Vec<HumanExilePermissionV1>,
    pub engine_context: HumanEngineContextV1,
    pub surface_context: HumanSurfaceContextV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phased_out: Option<Vec<HumanPhasedOutPermanentV1>>,
}

impl Project for PublicObservationProjectionV5 {
    type Output = HumanPublicProjectionV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        let surface = &self.surface;
        Ok(HumanPublicProjectionV1 {
            turn: surface.turn.project(handles)?,
            phase: surface.phase.project(handles)?,
            active_player: surface.active_player.project(handles)?,
            priority_player: surface.priority_player.project(handles)?,
            initiative: surface.initiative.project(handles)?,
            life_totals: surface.life_totals.project(handles)?,
            mana_pools: surface.mana_pools.project(handles)?,
            hand_counts: surface.hand_counts.project(handles)?,
            library_counts: surface.library_counts.project(handles)?,
            player_status: surface.player_status.project(handles)?,
            battlefield: surface.battlefield.project(handles)?,
            graveyards: surface.graveyards.project(handles)?,
            exile: surface.exile.project(handles)?,
            stack: surface.stack.project(handles)?,
            combat: surface.combat.project(handles)?,
            continuous_effects: surface.continuous_effects.project(handles)?,
            object_relations: surface.object_relations.project(handles)?,
            exile_play_permissions: surface.exile_play_permissions.project(handles)?,
            engine_context: surface.engine_context.project(handles)?,
            surface_context: surface.surface_context.project(handles)?,
            phased_out: self.phased_out.project(handles)?,
        })
    }
}

pub type HumanStagedEscapeV1 = v6::PendingStagedEscapeV1<HumanCardRefV1>;

impl Project for v6::PendingStagedEscapeV1 {
    type Output = HumanStagedEscapeV1;
    fn project(&self, handles: &mut Handles) -> Result<Self::Output, Error> {
        use v6::EscapeStageV1::{ChoosingRoute, Paying};
        let stage = match &self.stage {
            ChoosingRoute { routes } => ChoosingRoute {
                routes: routes.clone(),
            },
            Paying {
                breach,
                costs_chosen,
                order_chosen,
                groups,
                x_options,
            } => Paying {
                breach: *breach,
                costs_chosen: *costs_chosen,
                order_chosen: *order_chosen,
                x_options: x_options.clone(),
                groups: groups
                    .iter()
                    .map(|g| {
                        Ok(v6::EscapeGroupV1 {
                            kind: g.kind,
                            escape: g.escape,
                            count: g.count,
                            min_card_types: g.min_card_types,
                            selected: g.selected.project(handles)?,
                            covered_card_types: g.covered_card_types,
                            can_finish: g.can_finish,
                            finished: g.finished,
                        })
                    })
                    .collect::<Result<_, Error>>()?,
            },
        };
        Ok(HumanStagedEscapeV1 {
            source: self.source.project(handles)?,
            controller: self.controller,
            stage,
        })
    }
}

record!(HumanCastObjectCostV1, v6::PendingCastObjectCostV6, {
    source: HumanCardRefV1, controller: PlayerSeatV1, cast_method: CastMethodV4,
    cost_kind: CostKind, required_count: u32, selected: Vec<HumanCardRefV1>, remaining_count: u32,
});
record!(HumanChosenCreatureCostV1, v6::PendingChosenCreatureCostV6, {
    source: HumanCardRefV1, controller: PlayerSeatV1, selected_zone: ChosenCreatureCostZoneV1,
});
record!(HumanFinalizedCreatureCostV1, v6::FinalizedChosenCreatureCostV6, {
    stack_index: u32, source: HumanCardRefV1, chosen: HumanCardRefV1, power_lki: i32,
});
record!(HumanLibraryChoiceV1, v6::DecisionLocalLibraryV6, {
    chooser: PlayerSeatV1, library_owner: PlayerSeatV1, cards: Vec<HumanPrivateCardV1>,
});
record!(HumanHistoricalSourceV1, v6::HistoricalPublicSourceV6, {
    context: v6::HistoricalSourceContextV6, source: HumanCardRefV1, stack_item_kind: StackItemKindV2,
});
record!(HumanExtensionsV1, v6::PolicyObservationExtensionsV6, {
    pending_cast_object_cost: Option<HumanCastObjectCostV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_staged_escape_v1: Option<HumanStagedEscapeV1>,
    decision_local_library: Option<HumanLibraryChoiceV1>,
    historical_public_sources: Vec<HumanHistoricalSourceV1>, pending_chosen_creature_cost: Option<HumanChosenCreatureCostV1>,
    finalized_chosen_creature_costs: Vec<HumanFinalizedCreatureCostV1>,
    pending_ward_payment: Option<v6::WardPaymentV6>, queued_ward_payments: Vec<v6::QueuedWardPaymentV6>,
});

pub(super) fn project_decision(
    observation: &v6::ObservationV6,
    actions: &[ActionSemanticV1],
    human: PlayerSeatV1,
    prompt_seq: u64,
) -> Result<(HumanDecisionV1, Vec<u32>), Error> {
    project_with_labels(
        observation,
        actions,
        human,
        prompt_seq,
        None,
        |action, handles| super::labels::label(action, observation, handles, human),
    )
}

pub(super) fn project_with_labels(
    observation: &v6::ObservationV6,
    actions: &[ActionSemanticV1],
    human: PlayerSeatV1,
    prompt_seq: u64,
    pauper_grants: Option<&[Option<CardStableRefV1>]>,
    label_for: impl Fn(&ActionSemanticV1, &Handles) -> Result<String, Error>,
) -> Result<(HumanDecisionV1, Vec<u32>), Error> {
    if observation.acting_player != human {
        return Err(Error::NotHumanTurn);
    }
    if actions.is_empty() {
        return Err(Error::UnsupportedPrompt);
    }
    let mut handles = Handles::new(observation).map_err(|error| {
        projection_diagnostic_error("handles_init", error, observation, actions, human, None)
    })?;
    let initial = project_state(observation, &mut handles).map_err(|error| {
        projection_diagnostic_error("initial_state", error, observation, actions, human, None)
    })?;
    match pauper_grants {
        Some(grants) => handles.canonicalize_pauper(&initial, observation, grants),
        None => handles.canonicalize(&initial),
    }
    .map_err(|error| {
        projection_diagnostic_error(
            "canonical_handles",
            error,
            observation,
            actions,
            human,
            None,
        )
    })?;
    let state = project_state(observation, &mut handles).map_err(|error| {
        projection_diagnostic_error("final_state", error, observation, actions, human, None)
    })?;
    let mut choices = Vec::with_capacity(actions.len());
    for (index, action) in actions.iter().enumerate() {
        let label = label_for(action, &handles).map_err(|error| {
            projection_diagnostic_error(
                "action_label",
                error,
                observation,
                actions,
                human,
                Some(&choices),
            )
        })?;
        choices.push((
            label,
            u32::try_from(index).map_err(|_| Error::InvalidAction)?,
        ));
    }
    choices.sort_by(|a, b| a.0.cmp(&b.0));
    if choices.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(projection_diagnostic_error(
            "duplicate_labels",
            Error::UnsupportedPrompt,
            observation,
            actions,
            human,
            Some(&choices),
        ));
    }
    Ok(publish(state, choices, human, prompt_seq))
}

fn publish(
    state: HumanVisibleStateV1,
    choices: Vec<(String, u32)>,
    human: PlayerSeatV1,
    prompt_seq: u64,
) -> (HumanDecisionV1, Vec<u32>) {
    let engine_indexes = choices
        .iter()
        .map(|(_, engine_index)| *engine_index)
        .collect();
    let actions = choices
        .into_iter()
        .enumerate()
        .map(|(index, (label, _))| HumanLegalActionV1 {
            action_index: index as u32,
            label,
        })
        .collect();
    (
        HumanDecisionV1 {
            schema: "mtg-kernel-human-decision/v1".into(),
            human_seat: human,
            prompt_seq,
            state,
            actions,
        },
        engine_indexes,
    )
}

/// Diagnostics preserve the engine vector, including duplicate labels.
#[cfg(feature = "gameplay-decision-trace-v1")]
pub(crate) fn gameplay_trace_labels_v1(
    observation: &v6::ObservationV6,
    actions: &[ActionSemanticV1],
) -> Result<Vec<String>, Error> {
    let mut handles = Handles::new(observation)?;
    // Register only the already projected visible facts. Diagnostic labels keep
    // engine order and do not need the UI's canonical graph/tie ordering.
    project_state(observation, &mut handles)?;
    actions
        .iter()
        .map(|action| {
            super::labels::label(action, observation, &handles, observation.acting_player)
                .or_else(|_| gameplay_trace_semantic_label_v1(action, &handles))
        })
        .collect()
}

#[cfg(feature = "gameplay-decision-trace-v1")]
fn gameplay_trace_semantic_label_v1(
    action: &ActionSemanticV1,
    handles: &Handles,
) -> Result<String, Error> {
    fn name_refs(value: &mut serde_json::Value, handles: &Handles) -> Result<(), Error> {
        match value {
            serde_json::Value::Object(fields) if fields.contains_key("arena_id") => {
                let reference: CardStableRefV1 = serde_json::from_value(value.clone())
                    .map_err(|_| Error::InvalidVisibleReference)?;
                *value = serde_json::Value::String(handles.name(&reference)?);
            }
            serde_json::Value::Object(fields) => {
                for child in fields.values_mut() {
                    name_refs(child, handles)?;
                }
            }
            serde_json::Value::Array(children) => {
                for child in children {
                    name_refs(child, handles)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut semantic = serde_json::to_value(action).map_err(|_| Error::InvalidVisibleReference)?;
    name_refs(&mut semantic, handles)?;
    Ok(format!("Engine semantic: {semantic}"))
}

fn projection_diagnostic_error(
    stage: &str,
    error: Error,
    observation: &v6::ObservationV6,
    actions: &[ActionSemanticV1],
    human: PlayerSeatV1,
    labels: Option<&[(String, u32)]>,
) -> Error {
    // Opt-in backend-only preflight diagnostic, never a human response.
    // The first failure owns a fresh path; prior evidence is never overwritten.
    if let Some(path) = std::env::var_os("MTG_KERNEL_HUMAN_LABEL_DIAGNOSTIC") {
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            let _ = serde_json::to_writer(
                &mut file,
                &serde_json::json!({
                    "schema":"mtg-kernel-human-projection-preflight-diagnostic/v1",
                    "stage":stage,"error":error,"human_seat":human,"actions":actions,
                    "labels":labels,"actor_visible_observation":observation,
                }),
            );
            let _ = file.sync_all();
        }
    }
    error
}

#[cfg(test)]
mod stack_target_tests {
    use super::*;

    fn handles() -> Handles {
        Handles {
            rows: Vec::new(),
            current_battlefield: Vec::new(),
            effect_timestamps: Vec::new(),
            departed_stack_targets: Vec::new(),
        }
    }

    fn source() -> CardStableRefV1 {
        CardStableRefV1 {
            arena_id: 4312,
            card_db_id: crate::card_def::card_id_by_name("Island").unwrap(),
            owner: PlayerSeatV1::P0,
            controller: PlayerSeatV1::P0,
            zone: Zone::Battlefield,
            zone_change_count: 19,
        }
    }

    #[test]
    fn stack_targets_use_public_rows_and_ignore_internal_id_renumbering() {
        let mut results = Vec::new();
        for offset in [0, 80000] {
            let mut handles = handles();
            let mut projected = Vec::new();
            for index in 0..2 {
                let target = TargetRefV1::StackItem {
                    stack_item_id: 9999 + offset + u64::from(index),
                    stack_index: Some(index),
                    source: source(),
                    controller: PlayerSeatV1::P0,
                    kind: StackItemKindV2::ActivatedAbility,
                };
                projected.push(target.project(&mut handles).unwrap());
            }
            assert_ne!(projected[0], projected[1]);
            let json = serde_json::to_string(&projected).unwrap();
            for hidden in ["stack_item_id", "arena_id", "zone_change_count"] {
                assert!(!json.contains(hidden));
            }
            results.push(json);
        }
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn departed_stack_targets_keep_distinct_local_references() {
        let mut handles = handles();
        let target = |stack_item_id| TargetRefV1::StackItem {
            stack_item_id,
            stack_index: None,
            source: source(),
            controller: PlayerSeatV1::P0,
            kind: StackItemKindV2::TriggeredAbility,
        };
        let first = target(10001).project(&mut handles).unwrap();
        let second = target(10002).project(&mut handles).unwrap();
        assert_ne!(first, second);
        assert_eq!(first, target(10001).project(&mut handles).unwrap());
        assert_eq!(
            handles.stack_target_label(10001, None).unwrap(),
            "departed stack item #1"
        );
    }

    #[test]
    fn old_target_variants_keep_their_json_shape() {
        let mut handles = handles();
        let player = TargetRefV1::Player {
            player: PlayerSeatV1::P0,
        }
        .project(&mut handles)
        .unwrap();
        assert_eq!(
            serde_json::to_value(player).unwrap(),
            serde_json::json!({
                "target_kind": "player", "player": PlayerSeatV1::P0
            })
        );
        let object = TargetRefV1::Object { object: source() }
            .project(&mut handles)
            .unwrap();
        assert_eq!(
            serde_json::to_value(object).unwrap(),
            serde_json::json!({
                "target_kind": "object",
                "object": { "handle": "c1", "name": "Island", "owner": PlayerSeatV1::P0,
                    "controller": PlayerSeatV1::P0, "zone": Zone::Battlefield }
            })
        );
    }
}
