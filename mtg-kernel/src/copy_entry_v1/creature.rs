//! Optional, untargeted creature copies. Freeze the battlefield before the
//! first member of a simultaneous entry, then bind the offer to the actual
//! entrant. The existing entry-choice window defers triggers and SBAs.
use super::*;
use crate::card_def::{CardType, Keywords};
use crate::eternal_cube_c8b_v1 as copies;
use crate::event::ProposedEvent;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CreatureCopyRuleV1 {
    ManaSpent {
        added_subtype: Subtype,
        added_keyword: Keywords,
    },
}

/// A layer-one exception, including on subsequent copies. It confers no
/// additional copy choice. Absence adds no bytes to existing state hashes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CreatureGrantV1(Option<(Subtype, Keywords)>);

impl Hash for CreatureGrantV1 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        if let Some(grant) = self.0 {
            b"creature-copy-grant/v1".hash(h);
            grant.hash(h);
        }
    }
}

impl CreatureGrantV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub(crate) fn keywords(self) -> Keywords {
        self.0.map_or(Keywords::NONE, |(_, keywords)| keywords)
    }

    pub(super) fn subtype(self) -> Option<Subtype> {
        self.0.map(|(subtype, _)| subtype)
    }

    pub(super) fn apply(self, mods: &mut C8bCopyModsV1) {
        if let Some((subtype, _)) = self.0 {
            mods.merge_subtypes(&[subtype]);
            mods.creature_grant_v1 = self;
        }
    }

    pub(crate) fn install_on_copy(self, state: &mut GameState, object: ObjectId) {
        if self.is_empty() || state.objects.get(object).zone != Zone::Battlefield {
            return;
        }
        let live = state.objects.get(object);
        let (definition, face) = (live.card_def, live.v4.face_index);
        let mut mods = current_copy_mods(
            state,
            ObjectLinkV4 {
                object,
                zone_change_count: live.zone_change_count,
            },
        )
        .unwrap_or_default();
        self.apply(&mut mods);
        copies::apply_copied_characteristics(state, object, definition, face, mods);
    }
}

pub(super) fn entry_rule_for_link(
    state: &GameState,
    link: ObjectLinkV4,
) -> Option<CreatureCopyRuleV1> {
    // The physical printing is the first archived definition. A later
    // temporary copy may itself have this entry rule.
    let physical = crate::standard_cards_v1::find_had_card_def(
        state,
        link.object,
        link.zone_change_count,
        Some,
    )?;
    crate::popular_w08_v1::copy_entry_rule(CARD_DEFS.get(usize::from(physical))?.name)
}

pub(super) fn creature_inherited_values(
    state: &GameState,
    source: AbilitySourceContractV4,
    before: usize,
) -> Option<&CopiableValuesV1> {
    let link = ObjectLinkV4 {
        object: source.source,
        zone_change_count: source.zone_change_count,
    };
    entry_rule_for_link(state, link)?;
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::CopyEntryProvenanceV1])
        .take_while(|(at, _)| *at < before)
        .find_map(|(_, event)| match event {
            CommittedEvent::CopyEntryProvenanceV1 { journal } => match journal.as_ref() {
                ProvenanceV1::EntryCopyApplied { host, values, .. } if *host == link => {
                    Some(values)
                }
                _ => None,
            },
            _ => None,
        })
}

impl CreatureCopyRuleV1 {
    pub(super) fn grant(self) -> CreatureGrantV1 {
        match self {
            Self::ManaSpent {
                added_subtype,
                added_keyword,
            } => CreatureGrantV1(Some((added_subtype, added_keyword))),
        }
    }
}

pub(crate) fn creature_grant(state: &GameState, object: ObjectId) -> CreatureGrantV1 {
    if read_state(state).is_none_or(|copies| copies.copy_mods.is_empty())
        || state.objects.get(object).v4.face_down_v1.is_some()
        || crate::standard_cards_v1::active_aegis_copy(state, object)
        || crate::eternal_legacy_e7a_v1::active_copy(state, object)
    {
        return CreatureGrantV1::default();
    }
    copies::active_copy_mods(state, object)
        .map(|mods| mods.creature_grant_v1)
        .unwrap_or_default()
}

/// CR 400.7 and 601.2h. The cast ledger records the committed payment after
/// cost changes. Only the immediately preceding stack incarnation can pay for
/// this entry. Spell copies, tokens and returns from other zones spent zero.
fn spent(state: &GameState, host: ObjectLinkV4, from: Option<Zone>) -> u16 {
    if from != Some(Zone::Stack) || state.objects.get(host.object).spell_copy_origin.is_some() {
        return 0;
    }
    state
        .eternal_v1
        .iter()
        .flat_map(|eternal| &eternal.vintage.cast_mana)
        .find(|paid| {
            paid.spell.object == host.object
                && paid.spell.zone_change_count.checked_add(1) == Some(host.zone_change_count)
        })
        .map_or(0, |paid| paid.total)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatureOfferV1 {
    pub(crate) host: ObjectLinkV4,
    pub(crate) choices: Vec<(ObjectLinkV4, CopiableValuesV1)>,
}

pub(crate) struct CreatureRosterV1 {
    start: usize,
    donors: Vec<(ObjectLinkV4, u16, CopiableValuesV1)>,
}

impl CreatureRosterV1 {
    pub(crate) fn capture(state: &GameState, entries: &[ProposedEvent]) -> Option<Self> {
        if !entries.iter().any(|entry| {
            let definition = match entry {
                ProposedEvent::ZoneChange(z) if z.to_zone == Zone::Battlefield => {
                    state.objects.get(z.object).card_def
                }
                ProposedEvent::CreateToken(t) => t.token_def,
                _ => return false,
            };
            has_creature_copy_rule(CARD_DEFS[usize::from(definition)].name)
        }) || crate::eternal_legacy_e7a_v1::active_dress_down_timestamp(state, None).is_some()
        {
            return None;
        }
        let donors = state
            .players
            .iter()
            .flat_map(|seat| seat.battlefield.iter().copied())
            .filter_map(|object| {
                let live = state.objects.try_get(object)?;
                if live.zone != Zone::Battlefield
                    || crate::state::object_is_phased_out(state, object)
                    || !crate::engine::object_has_type(state, object, CardType::Creature)
                {
                    return None;
                }
                Some((
                    ObjectLinkV4 {
                        object,
                        zone_change_count: live.zone_change_count,
                    },
                    crate::engine::object_mana_value(state, object),
                    capture_battlefield_copiable_values(state, object)?,
                ))
            })
            .collect();
        Some(Self {
            start: state.engine.event_log.len(),
            donors,
        })
    }

    pub(crate) fn publish(self, state: &mut GameState) {
        for at in self.start..state.engine.event_log.len() {
            let (object, from) = match state.engine.event_log[at] {
                CommittedEvent::ZoneChange {
                    object,
                    from,
                    to: Zone::Battlefield,
                    ..
                } => (object, Some(from)),
                CommittedEvent::CreateToken { object, .. } => (object, None),
                _ => continue,
            };
            let live = state.objects.get(object);
            if live.zone != Zone::Battlefield
                || live.v4.face_down_v1.is_some()
                || live.v4.face_index != 0
            {
                continue;
            }
            let Some(rule) =
                crate::popular_w08_v1::copy_entry_rule(CARD_DEFS[usize::from(live.card_def)].name)
            else {
                continue;
            };
            let host = ObjectLinkV4 {
                object,
                zone_change_count: live.zone_change_count,
            };
            let maximum = match rule {
                CreatureCopyRuleV1::ManaSpent { .. } => spent(state, host, from),
            };
            let choices: Vec<_> = self
                .donors
                .iter()
                .filter(|(donor, value, _)| donor.object != object && *value <= maximum)
                .map(|(donor, _, values)| (*donor, values.clone()))
                .collect();
            if !choices.is_empty() && offer(state, host).is_none() {
                state
                    .eternal_v1
                    .get_or_insert_with(Default::default)
                    .c8b
                    .creature_offers_v1
                    .push(CreatureOfferV1 { host, choices });
            }
        }
    }
}

fn offer(state: &GameState, host: ObjectLinkV4) -> Option<&CreatureOfferV1> {
    read_state(state)?
        .creature_offers_v1
        .iter()
        .find(|row| row.host == host)
}

pub(crate) fn creature_candidates(state: &GameState, host: ObjectLinkV4) -> Option<Vec<ObjectId>> {
    Some(
        offer(state, host)?
            .choices
            .iter()
            .map(|(donor, _)| donor.object)
            .collect(),
    )
}

pub(crate) fn answer_creature_copy(
    state: &mut GameState,
    host: ObjectLinkV4,
    selected: Option<ObjectId>,
) -> Result<(), String> {
    let rows = &mut state
        .eternal_v1
        .as_mut()
        .ok_or("missing creature offer")?
        .c8b
        .creature_offers_v1;
    let index = rows
        .iter()
        .position(|row| row.host == host)
        .ok_or("missing creature entry")?;
    let row = rows.remove(index);
    let Some(selected) = selected else {
        return Ok(());
    };
    let (donor, mut values) = row
        .choices
        .into_iter()
        .find(|(donor, _)| donor.object == selected)
        .ok_or("creature copy lost its frozen choice")?;
    let live = state.objects.get(host.object);
    let physical = live.card_def;
    let rule = crate::popular_w08_v1::copy_entry_rule(CARD_DEFS[usize::from(physical)].name)
        .ok_or("creature copy lost its entry rule")?;
    rule.grant().apply(&mut values.mods);
    let saved = copies::C8bSavedCopyV1 {
        host,
        card_def: physical,
        name: live.name.clone(),
        color_mask: live.v4.effective_color_mask,
        subtype_ids: live.v4.effective_subtype_ids.clone(),
        face_index: live.v4.face_index,
    };
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .c8b
        .permanent_copies
        .push(saved);
    let object = host.object;
    let (definition, face) = (values.card_def, values.face_index);
    let live = state.objects.get_mut(object);
    live.v4.copied_end_step_sacrifices_v1 = values.copied_end_step_sacrifices_v1;
    live.v4.copied_nightmare_v1 = values.copied_nightmare_v1;
    live.v4.ward_generic = crate::state::ObjectStateV4::from_card_def(definition).ward_generic;
    copies::apply_copied_characteristics(state, object, definition, face, values.mods.clone());
    if values.prototyped {
        crate::eternal_pauper_pf2c_v1::note_prototyped_entry(state, object);
    }
    crate::standard_cards_v1::note_copied_definitions(
        state,
        object,
        host.zone_change_count,
        &[physical, definition],
    );
    record_entry_copy_applied(state, host, donor, values).map_err(|crossed| {
        crossed.settle_at(state, object);
        crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1.to_string()
    })?;
    crate::fdn_raid_v1::apply_entry_counters(state, object, None);
    crate::standard_statics_v1::apply_conditional_entry_counters(state, object, None);
    copies::apply_copied_entry_effects(state, object, definition, face);
    // Sword of the Meek records the entrant's P/T before trigger collection.
    // Replace the provisional observation of the physical creature.
    if let Some(eternal) = &mut state.eternal_v1 {
        eternal.c4c.sword_entries.retain(|entry| *entry != host);
    }
    crate::eternal_cube_c4c_v1::apply_entry(state, object);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{self, advance_until_decision, issue_and_step_for_test, Action, Decision};
    use crate::mana::ManaColor;
    use crate::state::Step;
    const P0: PlayerId = PlayerId::P0;
    const P1: PlayerId = PlayerId::P1;

    fn id(name: &str) -> u16 {
        card_id_by_name(name).unwrap_or_else(|| panic!("missing {name}"))
    }

    fn scene() -> GameState {
        let cards = [
            "Island",
            "Island",
            "Mockingbird",
            "Wall of Roots",
            "Sphere of Resistance",
            "Root Maze",
            "Phantasmal Image",
        ]
        .map(id);
        let mut state = GameState::new_from_libraries(
            &cards,
            &cards,
            |i| CARD_DEFS[usize::from(i)].object_name.into(),
            1178,
        );
        state.step = Step::Main1;
        state.active_player = P0;
        state.priority_player = P0;
        state
    }

    fn place(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
        let seat = &mut state.players[player.index()];
        let index = seat
            .library
            .iter()
            .position(|&object| state.objects.get(object).card_def == id(name))
            .unwrap();
        let object = seat.library.remove(index);
        state.objects.get_mut(object).zone = zone;
        match zone {
            Zone::Hand => seat.hand.push(object),
            Zone::Graveyard => seat.graveyard.push(object),
            Zone::Battlefield => seat.battlefield.push(object),
            _ => unreachable!(),
        }
        object
    }

    fn copy_choice(state: &mut GameState, entering: ObjectId, count: u16, answer: u16) {
        for _ in 0..8 {
            match advance_until_decision(state) {
                Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                    issue_and_step_for_test(state, Action::Pass).unwrap();
                }
                Decision::ChooseEffectOption {
                    player: P0,
                    source,
                    option_count,
                } if source == entering => {
                    assert_eq!(state.objects.get(entering).zone, Zone::Battlefield);
                    assert_eq!(option_count, count);
                    *state = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
                    assert!(matches!(advance_until_decision(state),
                        Decision::ChooseEffectOption { source, option_count, .. }
                        if source == entering && option_count == count));
                    issue_and_step_for_test(state, Action::ChooseEffectOption(answer)).unwrap();
                    return;
                }
                other => panic!("unexpected entry decision {other:?}"),
            }
        }
        panic!("missing copy choice")
    }

    fn assert_grant(state: &GameState, host: ObjectId) {
        assert!(engine::has_effective_subtype(state, host, Subtype::Bird));
        assert!(engine::has_effective_keyword(state, host, Keywords::FLYING));
        assert!(engine::effective_keywords(state, host, Keywords::FLYING).has(Keywords::FLYING));
        let values = capture_battlefield_copiable_values(state, host).unwrap();
        assert!(values
            .mods
            .creature_grant_v1
            .keywords()
            .has(Keywords::FLYING));
        assert!(copy_mods_structurally_valid(
            &CARD_DEFS[usize::from(values.card_def)],
            values.face_index,
            &values.mods
        ));
    }

    #[test]
    fn tax_counts_as_spent_then_noncast_reentry_forgets_it() {
        let mut state = scene();
        let host = place(&mut state, P0, "Mockingbird", Zone::Hand);
        let wall = place(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        place(&mut state, P1, "Sphere of Resistance", Zone::Battlefield);
        state.objects.get_mut(wall).tapped = true;
        state.objects.get_mut(wall).counters.plus1_plus1 = 2;
        // X is forced to zero. The printed U and Sphere's tax are both paid.
        state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        advance_until_decision(&mut state);
        issue_and_step_for_test(&mut state, Action::CastSpell(host)).unwrap();
        copy_choice(&mut state, host, 2, 1);
        assert_eq!(state.objects.get(host).card_def, id("Wall of Roots"));
        assert_eq!(state.objects.get(host).counters.plus1_plus1, 0);
        assert!(!state.objects.get(host).tapped);
        assert_grant(&state, host);
        let token = crate::standard_cards_v1::create_token_copy(&mut state, host, P1).unwrap();
        assert!(state.objects.get(token).v4.is_token);
        assert_grant(&state, token);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(host, Zone::Graveyard),
        );
        assert_eq!(state.objects.get(host).card_def, id("Mockingbird"));
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(host, Zone::Battlefield),
        );
        assert!(copies::entry_choice_decision(&state).is_none());
        assert_eq!(state.objects.get(host).card_def, id("Mockingbird"));
        assert_grant(&state, token);
    }

    #[test]
    fn simultaneous_noncast_roster_excludes_coentrants_and_preserves_grants_on_copy() {
        let mut state = scene();
        let host = place(&mut state, P0, "Mockingbird", Zone::Graveyard);
        place(&mut state, P1, "Wall of Roots", Zone::Battlefield);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::create_token(id("Servo Token"), P1),
        );
        let servo = *state.players[1].battlefield.last().unwrap();
        place(&mut state, P1, "Root Maze", Zone::Battlefield);
        assert!(!state.objects.get(servo).tapped);
        event::propose_and_commit_batch(
            &mut state,
            vec![
                ProposedEvent::create_token(id("Green Insect Token"), P0),
                ProposedEvent::zone_change(host, Zone::Battlefield),
            ],
        );
        // Only the pre-existing MV-zero Servo is eligible.
        copy_choice(&mut state, host, 2, 1);
        assert_eq!(
            state.objects.get(host).card_def,
            state.objects.get(servo).card_def
        );
        assert!(!state.objects.get(host).v4.is_token);
        // Root Maze sees an artifact creature, even though the physical
        // card and the existing Servo are both untapped before the choice.
        assert!(state.objects.get(host).tapped);
        assert_grant(&state, host);
        let image = place(&mut state, P0, "Phantasmal Image", Zone::Graveyard);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(image, Zone::Battlefield),
        );
        // P0's Insect and host, then P1's Wall and Servo.
        copy_choice(&mut state, image, 5, 2);
        assert_grant(&state, image);
        assert!(engine::has_effective_subtype(
            &state,
            image,
            Subtype::Illusion
        ));
        assert!(
            capture_battlefield_copiable_values(&state, image)
                .unwrap()
                .mods
                .illusion_sacrifice
        );
    }
}
