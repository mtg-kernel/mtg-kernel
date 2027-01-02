use super::*;
use crate::card_def::{CARD_DEFS, KERNEL_CARDDB_HASH};
use crate::rl::{CardPublicV2, ObjectRelationPublicV4, StackItemPublicV2, TargetRefV1};
use crate::state::Zone;

impl Builder {
    pub(super) fn position(&mut self, visible: &Visible<'_>) -> Result<()> {
        let p = visible.projection;
        let s = &p.surface;
        let engine = &s.engine_context;
        // Limit this profile to the base player-view semantics. Older encoders
        // cannot supply these facts by relaxing their input checks.
        if visible.db != KERNEL_CARDDB_HASH
            || p.poison_counters.is_some()
            || p.poison_prevention.is_some()
            || p.restricted_mana.is_some()
            || p.ninja_emblems.is_some()
            || p.foundations_combat.is_some()
            || p.london_mulligans.is_some()
            || p.public_shroud.is_some()
            || p.meddling_mage_names.is_some()
            || p.copy_entry.is_some()
            || p.text_color_changes.is_some()
            || p.turn_schedule.is_some()
            || p.ward_payments.is_some()
            || p.staged_escape.is_some()
            || p.phased_out.is_some()
            || engine.wide_marked_damage.is_some()
            || engine.wide_plus_one_counters.is_some()
            || engine.trigger_uses.is_some()
            || engine.combat_damage_prevention.is_some()
            || engine.pending_legend_rule.is_some()
            || engine.planeswalkers.is_some()
            || !s.exile_play_permissions.is_empty()
            || s.surface_context.private_optional_cost.is_some()
            || s.hand_counts[index(visible.actor)] != visible.own.len()
            || !visible.hand[index(visible.actor)].is_empty()
        {
            return Err(Error::UnsupportedObservation);
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if p.exile_order.is_some() || !p.named_counters.is_empty() {
            return Err(Error::UnsupportedObservation);
        }
        self.flag(0, &format!("{:?}", s.phase))?;
        self.number(0, "TurnNumber", s.turn)?;
        if let Some(count) = p.creatures_attacked_this_turn {
            self.number(0, "AttackedThisTurn", count)?;
        }
        self.stop = self.entity("CARD", "StopChoosing")?;
        for seat in [Seat::P0, Seat::P1] {
            self.players[index(seat)] = self.entity("PLAYER", "player")?;
        }
        for seat in [Seat::P0, Seat::P1] {
            let i = index(seat);
            let player = self.player(seat);
            if seat == visible.actor {
                self.flag(player, "IsDecisionPlayer")?;
            }
            if seat == s.active_player {
                self.flag(player, "IsActivePlayer")?;
            }
            if seat == s.priority_player {
                self.flag(player, "HasPriority")?;
            }
            if s.initiative == Some(seat) {
                self.flag(player, "HasInitiative")?;
            }
            if engine.priority_passes[i] {
                self.flag(player, "PassedPriority")?;
            }
            let status = &s.player_status[i];
            if status.has_lost || status.drew_from_empty {
                return Err(Error::UnsupportedObservation);
            }
            if let Some(dungeon) = status.dungeon.dungeon_id {
                self.number(player, "Dungeon", dungeon)?;
            }
            if let Some(room) = status.dungeon.room_id {
                self.number(player, "Room", room)?;
            }
            for id in &status.dungeon.completed_dungeons {
                self.number(player, "CompletedDungeon", *id)?;
            }
            self.number(player, "LifeTotal", s.life_totals[i])?;
            self.number(player, "LibrarySize", s.library_counts[i])?;
            self.number(player, "HandSize", s.hand_counts[i])?;
            self.number(
                player,
                "LandsPlayed",
                s.player_status[i].lands_played_this_turn,
            )?;
            self.number(
                player,
                "SpellsCast",
                s.player_status[i].spells_cast_this_turn,
            )?;
            self.number(player, "CardsDrawn", s.player_status[i].draws_this_turn)?;
            let mana = [
                "WhiteMana",
                "BlueMana",
                "BlackMana",
                "RedMana",
                "GreenMana",
                "ColorlessMana",
            ];
            for (name, amount) in mana.into_iter().zip(s.mana_pools[i]) {
                self.number(player, name, amount)?;
            }

            // A remembered name/position is not a live object. In particular
            // it cannot become a target simply by sharing an old arena index.
            let mut known = visible.library[i].iter().collect::<Vec<_>>();
            known.sort_by_key(|x| x.position);
            let mut previous = None;
            for entry in known {
                let card = &entry.card.stable;
                if card.owner != seat
                    || card.zone != Zone::Library
                    || entry.position as usize >= s.library_counts[i]
                    || previous == Some(entry.position)
                {
                    return Err(Error::UnresolvedReference);
                }
                previous = Some(entry.position);
                let node = self.printed(card)?;
                self.number(node, "KnownLibraryPosition", entry.position)?;
            }
            if visible.hand[i].len() > s.hand_counts[i] {
                return Err(Error::UnresolvedReference);
            }
            let mut revealed = visible.hand[i].iter().collect::<Vec<_>>();
            revealed.sort_by_key(|c| c.stable.card_db_id);
            for c in revealed {
                if c.stable.owner != seat || c.stable.zone != Zone::Hand {
                    return Err(Error::UnresolvedReference);
                }
                let node = self.printed(&c.stable)?;
                self.flag(node, "KnownHand")?;
            }
        }
        for c in visible.own {
            if c.stable.owner != visible.actor || c.stable.zone != Zone::Hand {
                return Err(Error::UnresolvedReference);
            }
            self.register(&c.stable)?;
        }
        for c in s
            .battlefield
            .iter()
            .flatten()
            .chain(s.graveyards.iter().flatten())
            .chain(&s.exile)
        {
            if !matches!(
                c.stable.zone,
                Zone::Battlefield | Zone::Graveyard | Zone::Exile
            ) {
                return Err(Error::UnresolvedReference);
            }
            let node = self.register(&c.stable)?;
            self.public(node, c)?;
        }
        for relation in &s.object_relations {
            match relation {
                ObjectRelationPublicV4::AttachedTo {
                    object,
                    attached_to,
                } => {
                    self.edge(
                        self.resolve(attached_to)?,
                        self.resolve(object)?,
                        "attachment",
                    )?;
                }
                ObjectRelationPublicV4::ExiledBy { object, exiled_by } => {
                    self.edge(self.resolve(object)?, self.resolve(exiled_by)?, "ExiledBy")?;
                }
            }
        }
        for c in s.battlefield.iter().flatten() {
            for id in &c.attachments {
                let (child, node) = self.objects.get(id).ok_or(Error::UnresolvedReference)?;
                if child.zone != Zone::Battlefield {
                    return Err(Error::UnresolvedReference);
                }
                self.edge(self.resolve(&c.stable)?, *node, "attachment")?;
            }
        }
        self.combat(visible)?;
        let mut times = s
            .continuous_effects
            .iter()
            .map(|e| e.timestamp)
            .collect::<Vec<_>>();
        times.sort_unstable();
        times.dedup();
        for effect in &s.continuous_effects {
            let node = self.entity("ABILITY", "ContinuousEffect")?;
            // Only relative order within the visible effects can enter the model.
            let order = times
                .binary_search(&effect.timestamp)
                .map_err(|_| Error::UnsupportedObservation)?;
            self.number(node, "EffectOrder", order)?;
            self.number(node, "Layers", effect.layers)?;
            self.flag(node, &format!("{:?}", effect.duration))?;
            if effect.grants_haste {
                self.flag(node, "GrantsHaste")?;
            }
            if effect.global {
                self.flag(node, "Global")?;
            }
            self.number(node, "PowerDelta", effect.power_delta)?;
            self.number(node, "ToughnessDelta", effect.toughness_delta)?;
            self.number(node, "AddedKeywords", effect.add_keyword_mask)?;
            self.number(node, "RemovedKeywords", effect.remove_keyword_mask)?;
            if let Some(power) = effect.set_power {
                self.number(node, "SetPower", power)?;
            }
            if let Some(toughness) = effect.set_toughness {
                self.number(node, "SetToughness", toughness)?;
            }
            if let Some(minimum) = effect.minimum_blockers {
                self.number(node, "MinimumBlockers", minimum)?;
            }
            for (name, mask) in [
                ("AddColor", effect.add_color_mask),
                ("RemoveColor", effect.remove_color_mask),
                ("AddLandwalk", effect.add_landwalk_mask),
                ("RemoveLandwalk", effect.remove_landwalk_mask),
                ("PreventDamageFrom", effect.prevent_damage_from_color_mask),
            ] {
                if mask != 0 {
                    self.number(node, name, mask)?;
                }
            }
            if effect.damage_cannot_be_prevented {
                self.flag(node, "UnpreventableDamage")?;
            }
            if effect.ward_generic_delta != 0 {
                self.number(node, "WardDelta", effect.ward_generic_delta)?;
            }
            for id in &effect.add_subtype_ids {
                self.number(node, "AddSubtype", *id)?;
            }
            for id in &effect.remove_subtype_ids {
                self.number(node, "RemoveSubtype", *id)?;
            }
            if let Some(source) = &effect.source {
                self.edge(node, self.resolve(source)?, "source")?;
            }
            if let Some(controller) = effect.controller {
                self.edge(node, self.player(controller), "controller")?;
            }
            for object in &effect.affected_objects {
                self.edge(self.resolve(object)?, node, "AffectedBy")?;
            }
            for seat in &effect.affected_players {
                self.edge(self.player(*seat), node, "AffectedBy")?;
            }
        }
        for (index, item) in s.stack.iter().enumerate() {
            if index != item.stack_index as usize
                || item.counter_distribution.is_some()
                || item.counter_transfer.is_some()
                || item.thornscape_kickers_v1.is_some()
            {
                return Err(Error::UnsupportedObservation);
            }
            let node = self.entity("STACK_OBJECT", &format!("{:?}", item.stack_item_kind))?;
            self.stack.push(node);
            self.number(node, "StackIndex", index)?;
            self.edge(node, self.player(item.controller), "controller")?;
            if item.source.zone == Zone::Stack && !self.objects.contains_key(&item.source.arena_id)
            {
                self.register(&item.source)?;
            }
            self.edge(node, self.resolve(&item.source)?, "CardSource")?;
            self.number(node, "XValue", item.x_value)?;
            self.number(node, "Mode", item.mode_chosen)?;
            self.number(node, "Face", item.face_index)?;
            self.number(node, "Kicks", u8::from(item.kicked))?;
            if item.is_copy {
                self.flag(node, "Copy")?;
            }
            if item.madness_offer {
                self.flag(node, "MadnessOffer")?;
            }
            if item.is_flashback {
                self.flag(node, "Flashback")?;
            }
            if let Some(method) = item.cast_method {
                self.flag(node, &format!("Cast@{method:?}"))?;
            }
            for (i, paid) in item.paid_cost_refs.iter().enumerate() {
                self.edge(node, self.resolve(paid)?, &format!("Paid@{i}"))?;
            }
            self.grant(node, item.granted_ability.as_ref())?;
        }
        for (i, item) in s.stack.iter().enumerate() {
            self.targets(self.stack[i], &s.stack, &item.targets)?;
        }
        Ok(())
    }

    fn printed(&mut self, card: &Card) -> Result<usize> {
        let def = CARD_DEFS
            .get(usize::from(card.card_db_id))
            .ok_or(Error::UnresolvedReference)?;
        let nameless = self.face_up_forms.contains(card);
        if !nameless && matches!(def.name, "Face-down creature" | "Face-down card") {
            return Err(Error::UnsupportedObservation);
        }
        let name = if nameless {
            String::new()
        } else {
            crate::rl::card_name(card.card_db_id)
        };
        let kind = if card.zone == Zone::Battlefield {
            "PERMANENT"
        } else {
            "CARD"
        };
        let n = self.entity(kind, &name)?;
        self.leaf(
            n,
            &format!("{:?}", card.zone).to_ascii_uppercase(),
            None,
            "zone",
        )?;
        if card.zone == Zone::Battlefield {
            self.edge(n, self.player(card.controller), "controller")?;
        }
        if card.zone != Zone::Battlefield || card.owner != card.controller {
            self.edge(n, self.player(card.owner), "owner")?;
        }
        for t in def.types {
            self.leaf(n, &format!("{t:?}").to_ascii_uppercase(), None, "static")?;
        }
        for subtype in def.subtypes {
            self.leaf(
                n,
                &format!("{subtype:?}").to_ascii_uppercase(),
                None,
                "static",
            )?;
        }
        self.number(n, "ManaValue", def.mana_value)?;
        self.number(n, "GenericMana", def.cost.generic)?;
        self.number(n, "XSymbols", def.cost.x_count)?;
        for (i, pip) in def.cost.pips.iter().enumerate() {
            self.flag(n, &format!("Pip@{i}={pip:?}"))?;
        }
        self.number(n, "PrintedActivations", def.activated_abilities.len())?;
        Ok(n)
    }

    fn register(&mut self, card: &Card) -> Result<usize> {
        let n = self.printed(card)?;
        if self
            .objects
            .insert(card.arena_id, (card.clone(), n))
            .is_some()
        {
            return Err(Error::UnresolvedReference);
        }
        Ok(n)
    }

    fn public(&mut self, n: usize, c: &CardPublicV2) -> Result<()> {
        let stats = &c.characteristics;
        if c.creature_upgrade.is_some()
            || stats.effective_identity.is_some()
            || stats.legend_rules.is_some()
            || stats.legend_return_sources.is_some()
            || stats.base_pt_until_end_of_turn.is_some()
        {
            return Err(Error::UnsupportedObservation);
        }
        let flags = &stats.type_flags;
        let k = &stats.effective_keywords;
        for (enabled, name) in [
            (c.tapped, "Tapped"),
            (c.summoning_sick, "SummoningSick"),
            (c.is_token, "Token"),
            (c.skip_next_untap, "SkipNextUntap"),
            (flags.land, "IsLand"),
            (flags.creature, "IsCreature"),
            (flags.artifact, "IsArtifact"),
            (flags.enchantment, "IsEnchantment"),
            (flags.instant, "IsInstant"),
            (flags.sorcery, "IsSorcery"),
            (k.flying, "Flying"),
            (k.reach, "Reach"),
            (k.haste, "Haste"),
            (k.vigilance, "Vigilance"),
            (k.trample, "Trample"),
            (k.first_strike, "FirstStrike"),
            (k.double_strike, "DoubleStrike"),
            (k.deathtouch, "Deathtouch"),
            (k.menace, "Menace"),
            (k.defender, "Defender"),
            (k.lifelink, "Lifelink"),
            (k.hexproof, "Hexproof"),
            (k.indestructible, "Indestructible"),
            (k.protection_from_monocolored, "ProtectionFromMonocolored"),
        ] {
            if enabled {
                self.flag(n, name)?;
            }
        }
        self.number(n, "Damage", c.damage)?;
        if let Some(color) = c.chosen_color {
            self.flag(n, &format!("ChosenColor@{color:?}"))?;
        }
        if let Some(turn) = c.plotted_turn {
            self.number(n, "PlottedTurn", turn)?;
        }
        if let Some(turn) = c.entered_battlefield_turn {
            self.number(n, "EnteredBattlefieldTurn", turn)?;
        }
        for goad in &c.goaded_by {
            let node = self.entity("ABILITY", "Goad")?;
            self.edge(n, node, "GoadedBy")?;
            self.edge(node, self.player(goad.player), "controller")?;
            self.number(node, "Expires", goad.expires_at_turn)?;
        }
        self.number(n, "Face", c.face_index)?;
        self.number(n, "ColorMask", stats.effective_color_mask)?;
        self.number(n, "WardGeneric", k.ward_generic)?;
        self.number(n, "MinimumBlockers", k.minimum_blockers)?;
        self.number(n, "LandwalkMask", k.landwalk_mask)?;
        if let Some(x) = stats.effective_power {
            self.number(n, "Power", x)?;
        }
        if let Some(x) = stats.effective_toughness {
            self.number(n, "Toughness", x)?;
        }
        for id in &stats.effective_subtype_ids {
            self.flag(n, &format!("Subtype@{id}"))?;
        }
        let counters = &c.counters;
        for (name, count) in [
            ("+1/+1", i32::from(counters.plus1_plus1)),
            ("-1/-1", i32::from(counters.minus1_minus1)),
            ("-0/-1", i32::from(counters.minus0_minus1)),
            ("Stun", i32::from(counters.stun)),
            ("Lore", i32::from(counters.lore)),
            ("Oil", i32::from(counters.oil)),
            ("Charge", counters.charge),
            ("Net", counters.net),
        ] {
            if count != 0 {
                self.number(n, name, count)?;
            }
        }
        for a in &c.ability_uses_this_turn {
            self.number(
                n,
                &format!("Uses@{:?}@{}", a.ability_kind, a.ability_index),
                a.uses,
            )?;
        }
        Ok(())
    }

    fn combat(&mut self, v: &Visible<'_>) -> Result<()> {
        let p = &v.projection.surface;
        if p.combat.attackers_declared {
            self.flag(0, "AttackersDeclared")?;
        }
        if p.combat.blockers_declared {
            self.flag(0, "BlockersDeclared")?;
        }
        for (i, card) in p.combat.ordered_attackers.iter().enumerate() {
            self.number(self.resolve(card)?, "Attacking", i)?;
        }
        for (attacker, blockers) in &p.combat.attacker_to_ordered_blockers {
            for (i, blocker) in blockers.iter().enumerate() {
                self.edge(
                    self.resolve(blocker)?,
                    self.resolve(attacker)?,
                    &format!("Blocked@{i}"),
                )?;
            }
        }
        // Pending and committed order both matter in the Pauper damage
        // assignment. Continue per attacker across both views of the prefix.
        let mut pending = BTreeMap::<usize, std::collections::BTreeSet<usize>>::new();
        let mut pair = |b: &mut Self, blocker: &Card, attacker: &Card| {
            if blocker.controller != v.actor
                || attacker.controller == v.actor
                || blocker.zone != Zone::Battlefield
                || attacker.zone != Zone::Battlefield
            {
                return Err(Error::UnresolvedReference);
            }
            let (from, to) = (b.resolve(blocker)?, b.resolve(attacker)?);
            let seen = pending.entry(to).or_default();
            let ordinal = seen.len();
            if seen.insert(from) {
                b.edge(from, to, &format!("PendingBlock@{ordinal}"))?;
            }
            Ok(())
        };
        if let Some(context) = &p.surface_context.private_blockers {
            // Native order is (blocker, attacker), even for earlier attackers.
            for (blocker, attacker) in &context.accumulated {
                pair(self, blocker, attacker)?;
            }
        }
        if let Some(scan) = &v.projection.policy_surface_context.private_combat_selection {
            self.number(0, "CombatCandidate", scan.candidate_index)?;
            self.number(0, "CombatCandidates", scan.candidate_count)?;
            for (i, upcoming) in scan.remaining_after_current.iter().enumerate() {
                self.edge(0, self.resolve(upcoming)?, &format!("UpcomingCombat@{i}"))?;
            }
            if let Some(attacker) = &scan.attacker {
                for blocker in &scan.selected {
                    pair(self, blocker, attacker)?;
                }
            } else {
                for (i, card) in scan.selected.iter().enumerate() {
                    self.number(self.resolve(card)?, "SelectedAttacker", i)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn grant(&mut self, n: usize, grant: Option<&(Card, u16)>) -> Result<()> {
        if let Some((donor, ordinal)) = grant {
            if donor.zone != Zone::Exile {
                return Err(Error::UnresolvedReference);
            }
            self.edge(n, self.resolve(donor)?, "GrantedBy")?;
            self.number(n, "GrantedAbilityOrdinal", *ordinal)?;
        }
        Ok(())
    }

    pub(super) fn target(
        &self,
        stack: &[StackItemPublicV2],
        target: &TargetRefV1,
    ) -> Result<usize> {
        match target {
            TargetRefV1::Player { player } => Ok(self.player(*player)),
            TargetRefV1::Object { object } => self.resolve(object),
            TargetRefV1::StackItem {
                stack_index,
                source,
                controller,
                kind,
                ..
            } => {
                let i = stack_index.ok_or(Error::UnresolvedReference)? as usize;
                let item = stack.get(i).ok_or(Error::UnresolvedReference)?;
                if item.source != *source
                    || item.controller != *controller
                    || item.stack_item_kind != *kind
                {
                    return Err(Error::UnresolvedReference);
                }
                Ok(self.stack[i])
            }
        }
    }

    pub(super) fn targets(
        &mut self,
        n: usize,
        stack: &[StackItemPublicV2],
        targets: &[TargetRefV1],
    ) -> Result<()> {
        for (i, target) in targets.iter().enumerate() {
            self.edge(n, self.target(stack, target)?, &format!("TARGET@{i}"))?;
        }
        Ok(())
    }

    pub(super) fn extensions(&mut self, ext: &PolicyObservationExtensionsV6) -> Result<()> {
        if ext.decision_local_library.is_some()
            || ext.pending_chosen_creature_cost.is_some()
            || !ext.finalized_chosen_creature_costs.is_empty()
        {
            return Err(Error::UnsupportedObservation);
        }
        for source in &ext.historical_public_sources {
            // Only a complete, identical live incarnation can be reused here.
            // No attempt to relink historical sources after a zone change.
            self.resolve(&source.source)?;
        }
        if let Some(cost) = &ext.pending_cast_object_cost {
            let n = self.resolve(&cost.source)?;
            self.number(n, "CostRequired", cost.required_count)?;
            self.number(n, "CostRemaining", cost.remaining_count)?;
            self.flag(n, &format!("CostKind@{:?}", cost.cost_kind))?;
            for (i, card) in cost.selected.iter().enumerate() {
                self.edge(n, self.resolve(card)?, &format!("SelectedCost@{i}"))?;
            }
        }
        if let Some(payment) = &ext.pending_ward_payment {
            let item = *self
                .stack
                .get(payment.targeting_stack_index as usize)
                .ok_or(Error::UnresolvedReference)?;
            self.edge(0, item, "WardTarget")?;
            self.number(item, "WardPayment", payment.generic)?;
            self.flag(self.player(payment.payer), "WardPayer")?;
        }
        for queued in &ext.queued_ward_payments {
            let n = *self
                .stack
                .get(queued.stack_index as usize)
                .ok_or(Error::UnresolvedReference)?;
            let item = *self
                .stack
                .get(queued.payment.targeting_stack_index as usize)
                .ok_or(Error::UnresolvedReference)?;
            self.edge(n, item, "WardTarget")?;
            self.number(n, "WardPayment", queued.payment.generic)?;
            self.edge(self.player(queued.payment.payer), n, "QueuedWardPayment")?;
        }
        Ok(())
    }
}
