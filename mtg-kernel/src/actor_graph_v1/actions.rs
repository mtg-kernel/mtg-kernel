use super::*;
use crate::rl::{PendingEffectChoiceSemanticV4, MAX_TRIGGER_ORDER_OBJECTS};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Head {
    Priority = 0,
    Amount = 1,
    Target = 3,
    Choice = 4,
    Boolean = 5,
}

impl Builder {
    fn finish(mut self, head: Head, rows: Vec<usize>) -> Result<ActorGraphV1> {
        let mut sorted = rows.clone();
        sorted.sort_unstable();
        if sorted.is_empty() || sorted.windows(2).any(|w| w[0] == w[1]) {
            return Err(Error::UnsupportedMenu);
        }
        if head == Head::Boolean {
            if sorted != [0, 1] {
                return Err(Error::UnsupportedMenu);
            }
        } else {
            self.record.policy_node = sorted;
        }
        self.record.action_type = head as u8;
        self.flag(
            0,
            match head {
                Head::Priority => "PRIORITY",
                Head::Target => "CHOOSE_TARGET",
                Head::Amount => "CHOOSE_NUM",
                Head::Choice => "MAKE_CHOICE",
                Head::Boolean => "CHOOSE_USE",
            },
        )?;
        Ok(ActorGraphV1 {
            profile: ACTOR_GRAPH_PROFILE_V1,
            record: self.record,
            live_rows: rows,
        })
    }

    pub(super) fn triggers(
        mut self,
        view: &Visible<'_>,
        prefix: &[usize],
        remaining: &[usize],
    ) -> Result<ActorGraphV1> {
        let s = &view.projection.surface;
        if s.surface_context.private_discard.is_some() {
            return Err(Error::UnsupportedObservation);
        }
        let pending = &s.engine_context.pending_triggers;
        let total = pending
            .iter()
            .take_while(|t| t.controller == view.actor)
            .count();
        if !(2..=MAX_TRIGGER_ORDER_OBJECTS).contains(&total)
            || remaining.is_empty()
            || prefix.len() >= total
            || remaining.len() != total - prefix.len()
        {
            return Err(Error::InvalidPrefix);
        }
        let mut all: Vec<_> = prefix.iter().chain(remaining).copied().collect();
        all.sort_unstable();
        if all.into_iter().ne(0..total) {
            return Err(Error::InvalidPrefix);
        }
        let mut nodes = Vec::new();
        for (i, trigger) in pending.iter().enumerate() {
            if trigger.counter_distribution.is_some() || trigger.counter_transfer.is_some() {
                return Err(Error::UnsupportedObservation);
            }
            let source = trigger.source.as_ref().ok_or(Error::UnresolvedReference)?;
            let n = self.entity("ABILITY", &format!("{:?}", trigger.trigger_kind))?;
            self.edge(n, self.resolve(source)?, "source")?;
            self.edge(n, self.player(trigger.controller), "controller")?;
            if trigger.kicked {
                self.flag(n, "Kicked")?;
            }
            if i >= total {
                self.edge(0, n, &format!("LaterTrigger@{i}"))?;
            } else if let Some(position) = prefix.iter().position(|&index| index == i) {
                self.edge(0, n, &format!("OrderedTrigger@{position}"))?;
            } else {
                self.edge(0, n, "TriggerOrderOptionPile")?;
            }
            nodes.push(n);
        }
        self.finish(Head::Choice, remaining.iter().map(|&i| nodes[i]).collect())
    }

    pub(super) fn actions(
        mut self,
        view: &Visible<'_>,
        actions: &[Action],
    ) -> Result<ActorGraphV1> {
        let s = &view.projection.surface;
        let ctx = &s.engine_context;
        if !ctx.pending_triggers.is_empty()
            || ctx.pending_optional_cost.is_some()
            || ctx.pending_optional_cost_sacrifice.is_some()
            || ctx.pending_spell_copy.is_some()
        {
            return Err(Error::UnsupportedObservation);
        }
        if ctx.pending_discard.is_some() || s.surface_context.private_discard.is_some() {
            return self.cleanup_discard(view, actions);
        }
        if let Some(pending) = &ctx.pending_cast {
            let node = self.resolve(pending.source.as_ref().ok_or(Error::UnresolvedReference)?)?;
            self.flag(node, &format!("CastFrom@{:?}", pending.origin_zone))?;
            self.flag(self.player(pending.controller), "Casting")?;
            self.targets(node, &s.stack, &pending.chosen_targets)?;
            if let Some(mode) = pending.mode_chosen {
                self.number(node, "Mode", mode)?;
            }
            if let Some(mode) = pending.cast_mode {
                self.flag(node, &format!("Cast@{mode:?}"))?;
            }
            if let Some(kicked) = pending.kicked {
                self.number(node, "Kicks", u8::from(kicked))?;
            }
            if pending.is_flashback {
                self.flag(node, "Flashback")?;
            }
            if pending.additional_cost_discarded.is_some()
                || !pending.sacrifice_chosen.is_empty()
                || pending.thornscape_white_kicker_v1.is_some()
            {
                return Err(Error::UnsupportedObservation);
            }
        }
        if let Some(pending) = &ctx.pending_activation {
            let node = self.resolve(pending.source.as_ref().ok_or(Error::UnresolvedReference)?)?;
            self.flag(self.player(pending.controller), "Activating")?;
            self.grant(node, pending.granted_ability.as_ref())?;
            self.number(node, "ActivationIndex", pending.ability_index)?;
            self.targets(node, &s.stack, &pending.chosen_targets)?;
            if pending.cost_discard_paid.is_some()
                || !pending.object_cost_chosen.is_empty()
                || pending.crew_finished
                || pending.loyalty_x.is_some()
            {
                return Err(Error::UnsupportedObservation);
            }
        }
        if let Some(pending) = &ctx.pending_effect {
            self.flag(self.player(pending.controller), "ResolvingEffect")?;
            if let Some(choice) = &pending.choice {
                use PendingEffectChoiceSemanticV4::*;
                let (player, path) = match choice {
                    Targets {
                        player,
                        structural_path,
                        selected_targets,
                        ordered,
                        purpose,
                        ..
                    } => {
                        let source = self
                            .resolve(pending.source.as_ref().ok_or(Error::UnresolvedReference)?)?;
                        self.targets(source, &s.stack, selected_targets)?;
                        self.flag(0, &format!("Purpose@{purpose:?}"))?;
                        if *ordered {
                            self.flag(0, "OrderedTargets")?;
                        }
                        (player, structural_path)
                    }
                    Boolean {
                        player,
                        structural_path,
                        default,
                        purpose,
                    } => {
                        self.flag(0, &format!("Purpose@{purpose:?}"))?;
                        if let Some(value) = default {
                            self.number(0, "Default", u8::from(*value))?;
                        }
                        (player, structural_path)
                    }
                    Options {
                        creature_options: Some(_),
                        ..
                    } => return Err(Error::UnsupportedObservation),
                    Options {
                        player,
                        structural_path,
                        ..
                    }
                    | Color {
                        player,
                        structural_path,
                        ..
                    }
                    | Number {
                        player,
                        structural_path,
                        ..
                    } => (player, structural_path),
                };
                if *player != view.actor {
                    return Err(Error::InvalidDecision);
                }
                for (i, &part) in path.iter().enumerate() {
                    self.number(0, &format!("EffectBranch@{i}"), part)?;
                }
            }
        }
        let mut rows = Vec::with_capacity(actions.len());
        let mut head = None;
        for action in actions {
            let (kind, row) = self.action(view, action)?;
            if head.replace(kind).is_some_and(|old| old != kind) {
                return Err(Error::UnsupportedMenu);
            }
            rows.push(row);
        }
        self.finish(head.ok_or(Error::UnsupportedMenu)?, rows)
    }

    // Both players can miss a land drop before the first non-forced
    // decision. In that case the first menu can be a cleanup discard.
    fn cleanup_discard(mut self, view: &Visible<'_>, actions: &[Action]) -> Result<ActorGraphV1> {
        use crate::rl::{
            DiscardResumeSemanticV2, EngineDecisionStageV2, SurfaceDecisionStageV2,
            ZoneIndependentStepV1,
        };
        use std::collections::BTreeSet;

        let s = &view.projection.surface;
        let ctx = &s.engine_context;
        let surface = &s.surface_context;
        let (Some(pending), Some(pick)) = (&ctx.pending_discard, &surface.private_discard) else {
            return Err(Error::UnsupportedObservation);
        };
        if s.phase != ZoneIndependentStepV1::Cleanup
            || s.active_player != view.actor
            || pending.player != view.actor
            || pending.resume_stage != DiscardResumeSemanticV2::None
            || pending.resume_source.is_some()
            || ctx.current_stage != EngineDecisionStageV2::PendingDiscard
            || surface.current_stage != SurfaceDecisionStageV2::DiscardPick
            || !s.stack.is_empty()
            || ctx.pending_effect.is_some()
            || ctx.pending_activation.is_some()
            || ctx.pending_cast.is_some()
        {
            return Err(Error::UnsupportedObservation);
        }

        // The engine keeps the full hand until the last pick. Use only the
        // acting player's private partition and preserve each occurrence.
        let total = pending.count as usize;
        if view.own.len().checked_sub(7) != Some(total)
            || pick.remaining_needed == 0
            || total.checked_sub(pick.chosen.len()) != Some(pick.remaining_needed as usize)
        {
            return Err(Error::InvalidPrefix);
        }
        self.flag(0, "CleanupDiscard")?;
        self.number(0, "RemainingDiscards", pick.remaining_needed)?;
        let mut hand = view
            .own
            .iter()
            .map(|c| self.resolve(&c.stable))
            .collect::<Result<BTreeSet<_>>>()?;
        for (i, card) in pick.chosen.iter().enumerate() {
            let n = self.resolve(card)?;
            if !hand.remove(&n) {
                return Err(Error::InvalidPrefix);
            }
            self.edge(0, n, &format!("DiscardPicked@{i}"))?;
        }
        if hand.len() != pick.remaining_choices.len()
            || hand
                != pick
                    .remaining_choices
                    .iter()
                    .map(|c| self.resolve(c))
                    .collect::<Result<BTreeSet<_>>>()?
        {
            return Err(Error::InvalidPrefix);
        }
        let mut rows = Vec::with_capacity(actions.len());
        for action in actions {
            let Action::Discard { actor, cards } = action else {
                return Err(Error::UnsupportedMenu);
            };
            let [card] = cards.as_slice() else {
                return Err(Error::UnsupportedMenu);
            };
            let n = self.resolve(card)?;
            if *actor != view.actor || !hand.remove(&n) {
                return Err(Error::InvalidDecision);
            }
            rows.push(n);
        }
        if !hand.is_empty() {
            return Err(Error::UnsupportedMenu);
        }
        self.finish(Head::Target, rows)
    }

    fn ability(&mut self, name: &str, source: &Card) -> Result<usize> {
        let n = self.entity("ABILITY", name)?;
        self.edge(n, self.resolve(source)?, "source")?;
        Ok(n)
    }

    fn action(&mut self, view: &Visible<'_>, action: &Action) -> Result<(Head, usize)> {
        use crate::rl::ActionSemanticV1::*;
        let stack = &view.projection.surface.stack;
        let (actor, head, row) = match action {
            Pass { actor } => (
                actor,
                Head::Priority,
                self.entity("ABILITY", "PassAbility")?,
            ),
            PlayLand { actor, source } => {
                (actor, Head::Priority, self.ability("PlayLand", source)?)
            }
            CastSpell { actor, source } => {
                (actor, Head::Priority, self.ability("CastSpell", source)?)
            }
            PlotSpell { actor, source } => {
                (actor, Head::Priority, self.ability("PlotSpell", source)?)
            }
            ActivateManaAbility {
                actor,
                source,
                mana_choice,
                cost_target,
            } => {
                let n = self.ability("ManaAbility", source)?;
                if let Some(color) = mana_choice {
                    self.flag(n, &format!("Mana@{color:?}"))?;
                }
                if let Some(cost) = cost_target {
                    self.edge(n, self.resolve(cost)?, "CostTarget")?;
                }
                (actor, Head::Priority, n)
            }
            ActivateAbility {
                actor,
                source,
                ability_index,
                granted_ability,
            } => {
                let n = self.ability("ActivateAbility", source)?;
                self.number(n, "ActivationIndex", *ability_index)?;
                self.grant(n, granted_ability.as_ref())?;
                (actor, Head::Priority, n)
            }
            ChooseTarget {
                actor,
                source,
                remaining,
                target,
            } => {
                self.number(0, "RemainingTargets", *remaining)?;
                let n = self.target(stack, target)?;
                self.candidate(n, source)?;
                (actor, Head::Target, n)
            }
            ChooseCostTarget {
                actor,
                source,
                candidate,
                cost_kind,
                remaining,
            } => {
                self.number(0, "RemainingCostPicks", *remaining)?;
                self.flag(0, &format!("CostKind@{cost_kind:?}"))?;
                let n = self.resolve(candidate)?;
                self.candidate(n, source)?;
                (actor, Head::Target, n)
            }
            ChooseEffectTarget {
                actor,
                source,
                target,
                selected_count,
                min_targets,
                max_targets,
            } => {
                self.number(0, "SelectedTargets", *selected_count)?;
                self.number(0, "MinimumTargets", *min_targets)?;
                self.number(0, "MaximumTargets", *max_targets)?;
                let n = self.target(stack, target)?;
                self.candidate(n, source)?;
                (actor, Head::Target, n)
            }
            FinishTargetSelection {
                actor,
                source,
                selected_count,
            }
            | FinishEffectSelection {
                actor,
                source,
                selected_count,
            } => {
                self.number(0, "SelectedTargets", *selected_count)?;
                self.candidate(self.stop, source)?;
                (actor, Head::Target, self.stop)
            }
            ChooseEffectNumber {
                actor,
                source,
                number,
                minimum,
                maximum,
            } => {
                self.edge(0, self.resolve(source)?, "DecisionSource")?;
                self.number(0, "Minimum", *minimum)?;
                self.number(0, "Maximum", *maximum)?;
                let n = self.entity("ABILITY", &format!("Amount@{number}Name"))?;
                self.flag(n, "AmountChoice")?;
                self.number(n, "Amount", *number)?;
                self.edge(0, n, "AmountPile")?;
                (actor, Head::Amount, n)
            }
            ChooseEffectOption {
                actor,
                source,
                option_index,
                option_count,
            } => {
                self.number(0, "OptionCount", *option_count)?;
                let n = self.ability("Choice", source)?;
                self.number(n, "OptionIndex", *option_index)?;
                self.edge(0, n, "ChoicePile")?;
                (actor, Head::Choice, n)
            }
            ChooseSpellMode {
                actor,
                source,
                mode_index,
                mode_count,
            } => {
                self.number(0, "ModeCount", *mode_count)?;
                let n = self.ability("SpellMode", source)?;
                self.number(n, "Mode", *mode_index)?;
                self.edge(0, n, "ChoicePile")?;
                (actor, Head::Choice, n)
            }
            ChooseCastMode {
                actor,
                source,
                mode,
            } => {
                let n = self.ability(&format!("Cast@{mode:?}"), source)?;
                self.edge(0, n, "ChoicePile")?;
                (actor, Head::Choice, n)
            }
            ChooseEffectColor {
                actor,
                source,
                color,
            } => {
                let n = self.ability(&format!("Color@{color:?}"), source)?;
                self.edge(0, n, "ChoicePile")?;
                (actor, Head::Choice, n)
            }
            ChooseEffectBoolean {
                actor,
                source,
                value,
            } => {
                self.edge(0, self.resolve(source)?, "DecisionSource")?;
                self.flag(0, "UseEffect")?;
                (actor, Head::Boolean, usize::from(*value))
            }
            ChooseKicker { actor, source, pay } => {
                self.edge(0, self.resolve(source)?, "DecisionSource")?;
                self.flag(0, "Kicker")?;
                (actor, Head::Boolean, usize::from(*pay))
            }
            ChooseAttackerInclusion {
                actor,
                attacker,
                include,
            } => {
                self.edge(0, self.resolve(attacker)?, "CandidateAttacker")?;
                (actor, Head::Boolean, usize::from(*include))
            }
            ChooseBlockerInclusion {
                actor,
                attacker,
                blocker,
                include,
            } => {
                if attacker.controller == *actor || blocker.controller != *actor {
                    return Err(Error::UnresolvedReference);
                }
                self.edge(0, self.resolve(attacker)?, "CandidateAttacker")?;
                self.edge(0, self.resolve(blocker)?, "CandidateBlocker")?;
                (actor, Head::Boolean, usize::from(*include))
            }
            _ => return Err(Error::UnsupportedMenu),
        };
        if *actor != view.actor {
            return Err(Error::InvalidDecision);
        }
        Ok((head, row))
    }

    fn candidate(&mut self, n: usize, source: &Card) -> Result<()> {
        let context = self.resolve(source)?;
        self.edge(0, context, "DecisionSource")?;
        self.edge(n, context, "CandidateChoice")
    }
}
