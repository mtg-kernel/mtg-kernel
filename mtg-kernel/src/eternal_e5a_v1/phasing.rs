//! Phasing (702.26) for Talon Gates of Madara ("up to one target creature
//! phases out") and Vision Charm ("target artifact phases out").
//!
//! A phased-out permanent is treated as though it doesn't exist (702.26b).
//! It leaves every zone list and takes the command-zone marker without a zone
//! change (702.26d), so it keeps its incarnation (`zone_change_count`),
//! counters, damage, tapped state, summoning sickness and controller; nothing
//! sees it as a battlefield permanent, and effects that remember it by
//! incarnation apply again once it returns. During its controller's next
//! untap step, before permanents untap, it phases in under that player's
//! control (502.1). Phasing in or out is not a zone change, so no enter or
//! leave abilities trigger.
//!
//! Auras and Equipment attached to a permanent that phases out phase out with
//! it, indirectly, and stay attached to it (702.26g). They never phase in on
//! their own: they phase in along with that permanent, still attached, under
//! the control of whoever controlled them. A permanent that phases out
//! directly while attached to something (Vision Charm on an Equipment) is no
//! longer attached while phased out; it phases in attached to that object if
//! it is still the same battlefield permanent, and unattached otherwise
//! (702.26i).

use super::{e5a_state, live_link, read_state};
use crate::ids::{ObjectId, PlayerId};
use crate::state::{GameState, ObjectLinkV4, Zone};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

/// One phased-out permanent and the player who controlled it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhasedOutV1 {
    pub object: ObjectLinkV4,
    pub controller: PlayerId,
    /// Phased out indirectly (702.26g): the permanent it is attached to and
    /// phases in with. `None` for a permanent that phased out directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with: Option<ObjectLinkV4>,
    /// Phased out directly while attached (702.26i): the permanent it was
    /// attached to, to which it phases in attached if that permanent is still
    /// the same battlefield incarnation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_to: Option<ObjectLinkV4>,
    /// Last known information (608.2h): it had lifelink just before it
    /// phased out, so damage it deals while phased out (a resolving ability
    /// of it) has lifelink.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lifelink: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deathtouch: bool,
    /// Last known information (608.2h): its base power just before it phased
    /// out, for Curie's combat draw. Recorded only if such a draw of its own
    /// waited on the stack, and dropped once none does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_power: Option<u32>,
}

// A record without attachment facts hashes exactly as before they existed.
impl Hash for PhasedOutV1 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.object.hash(state);
        self.controller.hash(state);
        if let Some(with) = self.with {
            b"phased-out-indirectly/v1".hash(state);
            with.hash(state);
        }
        if let Some(attached_to) = self.attached_to {
            b"phased-out-attached-to/v1".hash(state);
            attached_to.hash(state);
        }
        if self.lifelink {
            b"phased-out-lifelink/v1".hash(state);
        }
        if self.deathtouch {
            b"phased-out-deathtouch/v1".hash(state);
        }
        if let Some(base_power) = self.base_power {
            b"phased-out-base-power/v1".hash(state);
            base_power.hash(state);
        }
    }
}

impl PhasedOutV1 {
    /// Whether this record names the live object at its recorded incarnation,
    /// still in the command-zone marker.
    fn holds(&self, state: &GameState) -> bool {
        state
            .objects
            .try_get(self.object.object)
            .is_some_and(|live| {
                live.zone == Zone::Command
                    && live.zone_change_count == self.object.zone_change_count
            })
    }
}

/// `object` phases out directly, and the permanents attached to it, and to
/// those, phase out indirectly with it.
pub(crate) fn phase_out(state: &mut GameState, object: ObjectId) {
    if state.objects.get(object).zone != Zone::Battlefield || phased_out(state, object) {
        return;
    }
    // Read last known information in the complete pre-phase battlefield.
    // Moving any member first can remove a continuous effect on another.
    let mut group = vec![(object, None)];
    let mut visited = std::collections::HashSet::from([object]);
    let mut hosts = vec![object];
    while let Some(host) = hosts.pop() {
        let link = live_link(state, host);
        for &id in &state.objects.get(host).attachments {
            if state.objects.get(id).zone == Zone::Battlefield && visited.insert(id) {
                group.push((id, Some(link)));
                hosts.push(id);
            }
        }
    }
    let group = group
        .into_iter()
        .map(|(id, with)| {
            let keyword = |value| crate::engine::has_effective_keyword(state, id, value);
            (
                id,
                with,
                keyword(crate::card_def::Keywords::LIFELINK),
                keyword(crate::card_def::Keywords::DEATHTOUCH),
                crate::eternal_legacy_e7a_v1::curie::waiting_draw_power(state, id),
            )
        })
        .collect::<Vec<_>>();
    // 702.26i: while phased out it is attached to nothing.
    let attached_to = state.objects.get(object).v4.attached_to;
    if let Some(host) = attached_to {
        if state.objects.try_get(host.object).is_some() {
            state
                .objects
                .get_mut(host.object)
                .attachments
                .retain(|&attached| attached != object);
        }
        state.objects.get_mut(object).v4.attached_to = None;
    }
    for (id, with, lifelink, deathtouch, base_power) in group {
        let attached = if id == object { attached_to } else { None };
        phase_out_one(state, id, with, attached, lifelink, deathtouch, base_power);
    }
}

fn phase_out_one(
    state: &mut GameState,
    id: ObjectId,
    with: Option<ObjectLinkV4>,
    attached_to: Option<ObjectLinkV4>,
    lifelink: bool,
    deathtouch: bool,
    base_power: Option<u32>,
) {
    let controller = state.objects.get(id).controller;
    let link = live_link(state, id);
    for seat in [PlayerId::P0, PlayerId::P1] {
        state.players[seat.index()]
            .battlefield
            .retain(|&object| object != id);
    }
    state.engine.combat.remove_from_combat(id);
    state.objects.get_mut(id).zone = Zone::Command;
    e5a_state(state).phased_out.push(PhasedOutV1 {
        object: link,
        controller,
        with,
        attached_to,
        lifelink,
        deathtouch,
        base_power,
    });
}

/// Whether `object` is phased out.
pub(crate) fn phased_out(state: &GameState, object: ObjectId) -> bool {
    read_state(state).is_some_and(|e5a| {
        e5a.phased_out
            .iter()
            .any(|phased| phased.object.object == object && phased.holds(state))
    })
}

/// For a phased-out `object`, whether it had lifelink when it phased out:
/// damage it deals now uses that last known information (608.2h). `None`
/// for a permanent that is not phased out.
pub(crate) fn last_known_lifelink(state: &GameState, object: ObjectId) -> Option<bool> {
    read_state(state)?
        .phased_out
        .iter()
        .find(|phased| phased.object.object == object && phased.holds(state))
        .map(|phased| phased.lifelink)
}

/// Last known deathtouch for damage dealt by a phased-out permanent.
pub(crate) fn last_known_deathtouch(state: &GameState, object: ObjectId) -> Option<bool> {
    read_state(state)?
        .phased_out
        .iter()
        .find(|phased| phased.object.object == object && phased.holds(state))
        .map(|phased| phased.deathtouch)
}

/// The base power recorded for `object` as it phased out. `None` if that
/// permanent is not phased out or had no combat draw waiting.
pub(crate) fn last_known_base_power(state: &GameState, object: ObjectLinkV4) -> Option<u32> {
    read_state(state)?
        .phased_out
        .iter()
        .find(|phased| phased.object == object && phased.holds(state))?
        .base_power
}

/// Drops the base power recorded for each permanent whose combat draw no
/// longer waits on the stack: it resolved, or something removed it.
pub(crate) fn forget_finished_draws(state: &mut GameState) {
    let Some(e5a) = read_state(state) else {
        return;
    };
    let finished: Vec<usize> = e5a
        .phased_out
        .iter()
        .enumerate()
        .filter(|(_, phased)| {
            phased.base_power.is_some()
                && !crate::eternal_legacy_e7a_v1::curie::draw_waits(state, phased.object)
        })
        .map(|(at, _)| at)
        .collect();
    for at in finished {
        e5a_state(state).phased_out[at].base_power = None;
    }
}

/// An indirect record and the ordinary attachment relation are two views of
/// the same link. A direct record carries no live attachment to a host.
pub(crate) fn validate_attachment_bindings(state: &GameState) -> Result<(), ObjectId> {
    let Some(e5a) = read_state(state) else {
        return Ok(());
    };
    for row in e5a.phased_out.iter().filter(|row| row.holds(state)) {
        let id = row.object.object;
        let live = state.objects.get(id);
        if row.with != live.v4.attached_to
            || row.with.is_some_and(|host| {
                row.attached_to.is_some()
                    || e5a
                        .phased_out
                        .iter()
                        .filter(|candidate| candidate.object == host && candidate.holds(state))
                        .count()
                        != 1
                    || state
                        .objects
                        .get(host.object)
                        .attachments
                        .iter()
                        .filter(|&&attachment| attachment == id)
                        .count()
                        != 1
            })
        {
            return Err(id);
        }
    }
    Ok(())
}

/// Cube and history must check the save before records() filters stale links.
/// Stack abilities can name a parked permanent. A physical spell cannot be one.
pub(crate) fn valid_for_projection(state: &GameState) -> bool {
    let rows = read_state(state).map_or(&[][..], |e| e.phased_out.as_slice());
    for (i, row) in rows.iter().enumerate() {
        let id = row.object.object;
        if !row.holds(state)
            || row.controller != state.objects.get(id).controller
            || rows[..i].iter().any(|p| p.object.object == id)
            || row
                .with
                .is_some_and(|host| !rows[..i].iter().any(|p| p.object == host))
            || row.attached_to.is_some_and(|host| host.object == id)
            || state.command.contains(&id)
            || state.exile.contains(&id)
            || state.players.iter().any(|p| {
                p.battlefield.contains(&id)
                    || p.hand.contains(&id)
                    || p.graveyard.contains(&id)
                    || p.library.contains(&id)
            })
            || state
                .stack
                .iter()
                .any(|s| s.kind == crate::state::StackItemKind::Spell && s.source == id)
        {
            return false;
        }
    }
    let parked = state
        .objects
        .iter()
        .filter(|(id, o)| o.zone == Zone::Command && !state.command.contains(id))
        .count();
    // Both readers already check reciprocal links and cycles in object_relations_public_v4.
    parked == rows.len()
}

/// Whether any permanent is phased out.
pub(crate) fn any(state: &GameState) -> bool {
    read_state(state).is_some_and(|e5a| e5a.phased_out.iter().any(|phased| phased.holds(state)))
}

/// The phased-out permanents still holding their incarnation, in the order
/// they phased out.
pub(crate) fn records(state: &GameState) -> Vec<PhasedOutV1> {
    read_state(state).map_or_else(Vec::new, |e5a| {
        e5a.phased_out
            .iter()
            .copied()
            .filter(|phased| phased.holds(state))
            .collect()
    })
}

/// `player`'s untap step: the permanents that phased out directly under
/// their control phase in, each with the permanents that phased out
/// indirectly with it.
pub(crate) fn phase_in(state: &mut GameState, player: PlayerId) {
    if let Err(source) = validate_attachment_bindings(state) {
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            source,
        ));
        return;
    }
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return;
    };
    if eternal.e5a.phased_out.is_empty() {
        return;
    }
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut eternal.e5a.phased_out)
        .into_iter()
        .partition(|phased| phased.with.is_none() && phased.controller == player);
    eternal.e5a.phased_out = rest;
    let mut reattachments = Vec::new();
    for phased in mine {
        let returned = phase_in_one(state, phased, player);
        if let Some(host) = phased.attached_to.filter(|_| returned) {
            reattachments.push((phased.object, host));
        }
        phase_in_attached(state, phased.object, returned);
    }
    // Phase-in is simultaneous. Restore direct links after every scheduled
    // host and its indirect children have returned.
    for (attachment, host) in reattachments {
        reattach(state, attachment, host);
    }
    // A Shapeshifter that phases in reads its controller's graveyard again.
    let _ = crate::full_text_v1::donor_refusal_at(
        state,
        crate::full_text_v1::DonorCheckSiteV1::PhaseIn,
    );
}

/// Returns `phased` to `controller`'s battlefield if it still holds its
/// incarnation.
fn phase_in_one(state: &mut GameState, phased: PhasedOutV1, controller: PlayerId) -> bool {
    if !phased.holds(state) {
        return false;
    }
    let id = phased.object.object;
    let live = state.objects.get_mut(id);
    live.zone = Zone::Battlefield;
    live.controller = controller;
    state.players[controller.index()].battlefield.push(id);
    true
}

/// The permanents that phased out indirectly with `host` phase in with it,
/// still attached (702.26g), each under its own controller. If `host` did not
/// return they phase in unattached.
fn phase_in_attached(state: &mut GameState, host: ObjectLinkV4, host_returned: bool) {
    let mut hosts = vec![(host, host_returned)];
    while let Some((host, host_returned)) = hosts.pop() {
        let Some(eternal) = state.eternal_v1.as_mut() else {
            return;
        };
        let (with_host, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut eternal.e5a.phased_out)
            .into_iter()
            .partition(|phased| phased.with == Some(host));
        eternal.e5a.phased_out = rest;
        for phased in with_host {
            let returned = phase_in_one(state, phased, phased.controller);
            if returned && !host_returned {
                detach(state, phased.object.object);
            }
            hosts.push((phased.object, returned));
        }
    }
}

/// Restores the attachment a directly phased-out attachment had, if its
/// host is still that battlefield incarnation (702.26i). State-based actions
/// then apply as usual.
fn reattach(state: &mut GameState, attachment: ObjectLinkV4, host: ObjectLinkV4) {
    let host_live = state.objects.try_get(host.object).is_some_and(|live| {
        live.zone == Zone::Battlefield && live.zone_change_count == host.zone_change_count
    });
    if !host_live || host.object == attachment.object {
        return;
    }
    state
        .objects
        .get_mut(host.object)
        .attachments
        .push(attachment.object);
    state.objects.get_mut(attachment.object).v4.attached_to = Some(host);
}

/// Clears `object`'s attachment to a host that did not phase in with it.
fn detach(state: &mut GameState, object: ObjectId) {
    let Some(host) = state.objects.get_mut(object).v4.attached_to.take() else {
        return;
    };
    if state.objects.try_get(host.object).is_some() {
        state
            .objects
            .get_mut(host.object)
            .attachments
            .retain(|&attached| attached != object);
    }
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod tests {
    use super::*;
    use crate::card_def::{card_id_by_name, CARD_DEFS};
    use crate::state::{GameObject, ObjectStateV4};

    fn game() -> GameState {
        let ids = vec![card_id_by_name("Island").unwrap(); 10];
        GameState::new_from_libraries(
            &ids,
            &ids,
            |id| CARD_DEFS[id as usize].object_name.into(),
            0x5048_4153_4532,
        )
    }

    fn put(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
        let card_def = card_id_by_name(name).unwrap();
        let object = state.objects.push(GameObject {
            card_def,
            name: CARD_DEFS[card_def as usize].object_name.into(),
            owner: player,
            controller: player,
            zone: Zone::Battlefield,
            tapped: false,
            summoning_sick: false,
            damage: 0,
            counters: Default::default(),
            attachments: Vec::new(),
            v4: ObjectStateV4::from_card_def(card_def),
            spell_copy_origin: None,
            plotted_turn: None,
            zone_change_count: 0,
        });
        state.players[player.index()].battlefield.push(object);
        object
    }

    fn attach(state: &mut GameState, attachment: ObjectId, host: ObjectId) {
        let link = live_link(state, host);
        state.objects.get_mut(host).attachments.push(attachment);
        state.objects.get_mut(attachment).v4.attached_to = Some(link);
    }

    fn on_battlefield(state: &GameState, player: PlayerId, object: ObjectId) -> bool {
        state.objects.get(object).zone == Zone::Battlefield
            && state.players[player.index()].battlefield.contains(&object)
    }

    /// 702.26g: an opponent's Aura and an Equipment on a creature phase out
    /// with it, stay attached, and phase in only with it, each under its own
    /// controller; an Aura on that Equipment follows too.
    #[test]
    fn attachments_phase_out_indirectly_and_phase_in_with_their_host() {
        let mut state = game();
        let creature = put(&mut state, PlayerId::P0, "Glaring Fleshraker");
        let spear = put(&mut state, PlayerId::P0, "Shadowspear");
        let aura = put(&mut state, PlayerId::P1, "Lifelink");
        attach(&mut state, spear, creature);
        attach(&mut state, aura, creature);
        let incarnations =
            [creature, spear, aura].map(|id| state.objects.get(id).zone_change_count);

        phase_out(&mut state, creature);
        for id in [creature, spear, aura] {
            assert!(phased_out(&state, id));
        }
        assert_eq!(state.objects.get(creature).attachments, vec![spear, aura]);
        state.validate_attachment_relations().unwrap();
        let rows = records(&state);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].with, None);
        assert_eq!(rows[1].with, Some(live_link(&state, creature)));
        assert_eq!(rows[2].with, Some(live_link(&state, creature)));

        // The Aura's controller's untap step does not phase it in.
        phase_in(&mut state, PlayerId::P1);
        assert!(phased_out(&state, aura));
        state.validate_attachment_relations().unwrap();

        phase_in(&mut state, PlayerId::P0);
        assert!(on_battlefield(&state, PlayerId::P0, creature));
        assert!(on_battlefield(&state, PlayerId::P0, spear));
        assert!(on_battlefield(&state, PlayerId::P1, aura));
        assert_eq!(state.objects.get(creature).attachments, vec![spear, aura]);
        state.validate_attachment_relations().unwrap();
        assert!(records(&state).is_empty());
        assert_eq!(
            [creature, spear, aura].map(|id| state.objects.get(id).zone_change_count),
            incarnations
        );
    }

    /// 702.26i: an Equipment that phases out directly is attached to nothing
    /// while phased out, and phases in attached to the same creature, or
    /// unattached once that creature is gone.
    #[test]
    fn a_directly_phased_out_attachment_phases_in_attached_or_unattached() {
        for creature_left in [false, true] {
            let mut state = game();
            let creature = put(&mut state, PlayerId::P0, "Glaring Fleshraker");
            let spear = put(&mut state, PlayerId::P0, "Shadowspear");
            attach(&mut state, spear, creature);

            phase_out(&mut state, spear);
            assert!(phased_out(&state, spear));
            assert!(!phased_out(&state, creature));
            assert!(state.objects.get(creature).attachments.is_empty());
            assert_eq!(state.objects.get(spear).v4.attached_to, None);
            state.validate_attachment_relations().unwrap();
            assert_eq!(
                records(&state)[0].attached_to,
                Some(live_link(&state, creature))
            );

            if creature_left {
                state.players[0].battlefield.retain(|&id| id != creature);
                let live = state.objects.get_mut(creature);
                live.zone = Zone::Graveyard;
                live.zone_change_count += 1;
                state.players[0].graveyard.push(creature);
            }
            phase_in(&mut state, PlayerId::P0);
            assert!(on_battlefield(&state, PlayerId::P0, spear));
            state.validate_attachment_relations().unwrap();
            if creature_left {
                assert_eq!(state.objects.get(spear).v4.attached_to, None);
            } else {
                assert_eq!(
                    state.objects.get(spear).v4.attached_to,
                    Some(live_link(&state, creature))
                );
                assert_eq!(state.objects.get(creature).attachments, vec![spear]);
            }
        }
    }

    #[test]
    fn direct_attachment_and_host_reattach_on_their_shared_untap() {
        let mut state = game();
        let creature = put(&mut state, PlayerId::P0, "Glaring Fleshraker");
        let spear = put(&mut state, PlayerId::P0, "Shadowspear");
        attach(&mut state, spear, creature);
        phase_out(&mut state, spear);
        phase_out(&mut state, creature);
        phase_in(&mut state, PlayerId::P0);
        assert_eq!(
            state.objects.get(spear).v4.attached_to,
            Some(live_link(&state, creature))
        );
        state.validate_attachment_relations().unwrap();
    }

    #[test]
    fn mixed_controller_restore_requires_the_indirect_link() {
        let mut state = game();
        let creature = put(&mut state, PlayerId::P0, "Glaring Fleshraker");
        let aura = put(&mut state, PlayerId::P1, "Lifelink");
        attach(&mut state, aura, creature);
        phase_out(&mut state, creature);
        let mut restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        restored.validate_attachment_relations().unwrap();
        e5a_state(&mut restored)
            .phased_out
            .iter_mut()
            .find(|row| row.object.object == aura)
            .unwrap()
            .with = None;
        assert_eq!(restored.validate_attachment_relations(), Err(aura));
        phase_in(&mut restored, PlayerId::P1);
        assert!(phased_out(&restored, aura));
    }

    #[test]
    fn dark_depths_retains_ice_counters_while_phased_out() {
        let mut state = game();
        let depths = put(&mut state, PlayerId::P0, "Dark Depths");
        let host = live_link(&state, depths);
        e5a_state(&mut state);
        state
            .eternal_v1
            .as_mut()
            .unwrap()
            .e7a
            .ice_counters
            .push((host, 10));
        phase_out(&mut state, depths);
        crate::eternal_legacy_e7a_v1::delayed_triggers(&mut state, &[]);
        phase_in(&mut state, PlayerId::P0);
        crate::eternal_legacy_e7a_v1::delayed_triggers(&mut state, &[]);
        assert_eq!(
            state.eternal_v1.as_ref().unwrap().e7a.ice_counters,
            vec![(host, 10)]
        );
        assert!(state.stack.is_empty());
    }

    #[test]
    fn phased_out_corpse_dance_and_breach_triggers_are_due_once() {
        let mut state = game();
        let creature = put(&mut state, PlayerId::P0, "Glaring Fleshraker");
        let host = live_link(&state, creature);
        e5a_state(&mut state);
        let eternal = state.eternal_v1.as_mut().unwrap();
        eternal.c5c.dance_exiles.push((host, PlayerId::P0));
        eternal.c9c.breach_sacrifices.push((host, PlayerId::P0));
        phase_out(&mut state, creature);
        assert!(crate::eternal_cube_c5c_v1::delayed_triggers(&mut state, &[]).is_empty());

        let end = crate::event::CommittedEvent::BeginningEndStep {
            active_player: PlayerId::P1,
            creature_died_this_turn: false,
        };
        {
            let corpse = crate::eternal_cube_c5c_v1::delayed_triggers(
                &mut state,
                std::slice::from_ref(&end),
            );
            let breach = crate::eternal_cube_c9c_v1::delayed_triggers(
                &mut state,
                std::slice::from_ref(&end),
            );
            assert_eq!((corpse.len(), breach.len()), (1, 1));
            for trigger in corpse.into_iter().chain(breach) {
                let binding = trigger.source_contract.unwrap();
                assert_eq!(binding.source, creature);
                assert_eq!(binding.zone, Zone::Battlefield);
                assert_eq!(binding.zone_change_count, host.zone_change_count);
            }
        }
        phase_in(&mut state, PlayerId::P0);
        assert!(crate::eternal_cube_c5c_v1::delayed_triggers(
            &mut state,
            std::slice::from_ref(&end)
        )
        .is_empty());
        assert!(crate::eternal_cube_c9c_v1::delayed_triggers(
            &mut state,
            std::slice::from_ref(&end)
        )
        .is_empty());
    }

    #[test]
    fn unearth_exile_is_not_queued_again_after_phase_in() {
        use crate::effect::EffectOp;
        use crate::event::{self, CommittedEvent, ProposedEvent};
        let mut state = game();
        let creature = put(&mut state, PlayerId::P0, "Phyrexian Dragon Engine");
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(creature, Zone::Graveyard),
        );
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(creature, Zone::Battlefield),
        );
        state.objects.get_mut(creature).v4.unearthed_v1 = true;
        state.engine.event_log.clear();
        phase_out(&mut state, creature);
        let end = CommittedEvent::BeginningEndStep {
            active_player: PlayerId::P0,
            creature_died_this_turn: false,
        };
        let due = |state: &mut GameState| {
            state
                .engine
                .event_history
                .push(end.clone())
                .defer_crossing_v1();
            state.engine.event_log.push(end.clone());
            crate::trigger::collect_and_process(state)
                .into_iter()
                .filter_map(|trigger| {
                    if let EffectOp::WarpExileBoundObject { object } = trigger.effect {
                        Some(object)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        let first = due(&mut state);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].object, creature);
        assert_eq!(first[0].expected_zone, Zone::Battlefield);
        phase_in(&mut state, PlayerId::P0);
        assert!(
            state.objects.get(creature).v4.unearthed_v1,
            "the leave-the-battlefield replacement still applies"
        );
        assert!(due(&mut state).is_empty());
    }

    /// A half-phased attachment pair (one end phased out, the other not) is
    /// malformed.
    #[test]
    fn an_attachment_split_across_phasing_is_rejected() {
        let mut state = game();
        let creature = put(&mut state, PlayerId::P0, "Glaring Fleshraker");
        let spear = put(&mut state, PlayerId::P0, "Shadowspear");
        attach(&mut state, spear, creature);
        phase_out(&mut state, creature);
        let mut split = state.clone();
        split.objects.get_mut(spear).zone = Zone::Battlefield;
        split.players[0].battlefield.push(spear);
        split
            .eternal_v1
            .as_mut()
            .unwrap()
            .e5a
            .phased_out
            .retain(|phased| phased.object.object != spear);
        assert!(split.validate_attachment_relations().is_err());
        state.validate_attachment_relations().unwrap();
    }
}
