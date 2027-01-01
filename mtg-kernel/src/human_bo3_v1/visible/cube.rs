//! Display only the authenticated V4 menu. The order of the session's
//! executable rows stays private and is preserved through both sorts.
use super::super::{labels, CubeMenu};
use super::*;
use crate::engine::OptionalCostChoice;
use crate::rl::{ActionSemanticV1 as A, CardStableRefV1 as Card};

mod choices;
mod facts;
mod modes;

pub(in crate::human_bo3_v1) fn project(
    menu: CubeMenu<'_>,
    prompt_seq: u64,
) -> Result<(HumanDecisionV1, Vec<u32>), Error> {
    let CubeMenu {
        session,
        observation,
        actions,
    } = menu;
    if actions.is_empty() || actions.iter().any(|a| matches!(a, A::Ambiguous { .. })) {
        return Err(Error::UnsupportedPrompt);
    }
    let mut handles = Handles::new(observation)?;
    let initial = project_state(observation, &mut handles)?;
    handles.order_handles(&initial, BTreeMap::new(), &(), true)?;
    let state = project_state(observation, &mut handles)?;
    let renderer = Renderer {
        facts: facts::Facts::read(&menu, &handles),
        numbers: crate::engine::x_choices::display(session.game_state(), actions),
        observation,
        handles: &handles,
    };
    let mut rows = Vec::with_capacity(actions.len());
    for (index, action) in actions.iter().enumerate() {
        let display = crate::rl_session::frozen_pending_trigger_semantic_v4(
            session.game_state(),
            action.clone(),
        );
        let mut text = renderer.label(&display, index);
        if let Some(extra) = renderer.facts.mana_bonus.get(&index) {
            text.push_str(extra);
        }
        rows.push((text, index as u32));
    }
    distinguish(&mut rows);
    // Preserve the existing No, Yes display indexes as well as the session's
    // answer order. The new wording would sort the first pile ahead of the second.
    for (text, index) in &mut rows {
        if let Some(label) = labels::named_boolean(
            session.game_state(),
            &actions[*index as usize],
            observation,
            &handles,
        )? {
            *text = label;
        }
    }
    Ok(publish(state, rows, observation.acting_player, prompt_seq))
}

fn distinguish(rows: &mut [(String, u32)]) {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    for group in rows.chunk_by_mut(|a, b| a.0 == b.0) {
        if group.len() > 1 {
            for (i, (text, _)) in group.iter_mut().enumerate() {
                text.push_str(&format!(" [choice {}]", i + 1));
            }
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
}

struct Renderer<'a> {
    facts: facts::Facts,
    numbers: Option<(crate::engine::x_choices::Kind, Vec<u16>)>,
    observation: &'a v6::ObservationV6,
    handles: &'a Handles,
}

fn color(c: ManaColor) -> &'static str {
    match c {
        ManaColor::W => "white",
        ManaColor::U => "blue",
        ManaColor::B => "black",
        ManaColor::R => "red",
        ManaColor::G => "green",
        ManaColor::C => "colorless",
    }
}

fn answer(yes: bool, positive: &str, negative: &str) -> String {
    if yes { positive } else { negative }.into()
}

impl Renderer<'_> {
    fn visible(&self, card: &Card) -> bool {
        let obs = self.observation;
        match card.zone {
            Zone::Hand => obs
                .own_hand
                .iter()
                .chain(obs.known_hand_cards.iter().flatten())
                .any(|c| c.stable == *card),
            Zone::Library => false,
            _ => self.handles.get(card).is_ok(),
        }
    }

    fn card(&self, card: &Card) -> String {
        if self.visible(card) {
            if let Ok(name) = self.handles.name(card) {
                return name;
            }
        }
        "the card".into()
    }

    fn target(&self, target: &TargetRefV1) -> String {
        match target {
            TargetRefV1::Player { player } => answer(
                *player == self.observation.acting_player,
                "yourself",
                "opponent",
            ),
            TargetRefV1::Object { object } => {
                if object.zone == Zone::Library {
                    // Only the current chooser's search or authorized look
                    // can name a library member. Never print a position.
                    let search = self
                        .observation
                        .extensions
                        .decision_local_library
                        .as_ref()
                        .is_some_and(|s| {
                            s.chooser == self.observation.acting_player
                                && s.cards.iter().any(|c| c.stable == *object)
                        });
                    let look = self
                        .observation
                        .known_library_cards
                        .iter()
                        .flatten()
                        .any(|c| c.card.stable == *object);
                    if search || look {
                        return self
                            .handles
                            .name(object)
                            .unwrap_or_else(|_| "a card".into());
                    }
                }
                self.card(object)
            }
            TargetRefV1::StackItem {
                stack_item_id,
                stack_index,
                source,
                ..
            } => {
                let row = self
                    .handles
                    .stack_target_label(*stack_item_id, *stack_index)
                    .unwrap_or_else(|_| "stack item".into());
                format!("{row} ({})", self.card(source))
            }
        }
    }

    fn trigger(&self, index: usize, reference: Option<&Card>) -> String {
        let pending = &self
            .observation
            .projection
            .surface
            .engine_context
            .pending_triggers;
        let occurrence = format!("trigger {}", index + 1);
        let Some(trigger) = pending.get(index) else {
            return occurrence;
        };
        let Some(source) = trigger
            .source
            .as_ref()
            .filter(|s| Some(*s) == reference && self.visible(s))
        else {
            return occurrence;
        };
        let kind = match trigger.trigger_kind {
            PendingTriggerKindV2::MadnessOffer => "madness ",
            PendingTriggerKindV2::TriggeredAbility if trigger.kicked => "kicked ",
            PendingTriggerKindV2::TriggeredAbility => "",
        };
        let summary = self
            .facts
            .triggers
            .get(index)
            .and_then(Option::as_ref)
            .map_or(String::new(), |text| format!(" ({text})"));
        format!("{} {kind}{occurrence}{summary}", self.card(source))
    }

    fn number(&self, source: &Card, index: u16) -> Option<String> {
        use crate::engine::x_choices::Kind;
        let (kind, values) = self.numbers.as_ref()?;
        let n = values.get(usize::from(index))?;
        Some(match kind {
            Kind::Mana => format!("X = {n}"),
            Kind::Life => format!("Pay {n} life (X = {n})"),
            // Kicker is the issuer's catch-all for additional X costs.
            // A splice code must never be presented as a kicker value.
            Kind::Kicker if self.definition(source)?.kicker_cost?.x_count > 0 => {
                format!("Kicker X = {n}")
            }
            Kind::Kicker => return None,
            Kind::Replicate => format!("Replicate {n} times"),
            Kind::Multikicker => format!("Kick {n} times"),
            Kind::Discard => format!("Discard {n} cards"),
            Kind::Loyalty => format!("Remove {n} loyalty counters (X = {n})"),
            Kind::PayAndDraw => format!("Pay {{{n}}} and draw {n} cards"),
        })
    }

    fn definition(&self, source: &Card) -> Option<&'static crate::card_def::CardDef> {
        if !self.visible(source) {
            return None;
        }
        crate::card_def::CARD_DEFS.get(usize::from(source.card_db_id))
    }

    fn escape_payment(&self, action: &A) -> Option<String> {
        let cost = self
            .observation
            .extensions
            .pending_staged_escape_v1
            .as_ref()?;
        let v6::EscapeStageV1::Paying {
            groups,
            order_chosen,
            ..
        } = &cost.stage
        else {
            return None;
        };
        let name = self.card(&cost.source);
        if !order_chosen {
            let A::ChooseEffectOption { option_index, .. } = action else {
                return None;
            };
            let order = answer(
                *option_index == 0,
                "additional cost first",
                "Breach exile first",
            );
            return Some(format!("Pay {order} for {name}"));
        }
        let g = groups
            .iter()
            .find(|g| !g.finished && g.count.is_none_or(|n| g.selected.len() < usize::from(n)))?;
        let n = g.selected.len();
        let group = match (g.min_card_types, g.covered_card_types, g.count) {
            (Some(min), Some(types), _) => {
                let cards = if n == 1 { "card" } else { "cards" };
                let kinds = if types == 1 {
                    "card type"
                } else {
                    "card types"
                };
                if g.can_finish {
                    format!("escape with {n} {cards}, {types} {kinds}")
                } else {
                    format!("escape with {n} {cards}, {types} {kinds}, need at least {min}")
                }
            }
            (_, _, Some(total)) => {
                let kind = if g.escape {
                    "Breach exile"
                } else {
                    "additional cost"
                };
                format!("{kind}, {n} of {total} chosen")
            }
            _ => format!(
                "improvise with {n} {} chosen",
                if n == 1 { "artifact" } else { "artifacts" }
            ),
        };
        let verb = match g.kind {
            CostKind::DiscardCards => "Discard",
            CostKind::ExileFromGraveyard if g.can_finish => "Also exile",
            CostKind::ExileFromGraveyard => "Exile",
            CostKind::TapPermanents => "Tap",
            CostKind::SacrificeLands
            | CostKind::SacrificePermanents
            | CostKind::SacrificeCreatures
            | CostKind::SacrificeArtifacts => "Sacrifice",
            _ => return None,
        };
        let pick = match action {
            A::ChooseCostTarget { candidate, .. } => self.card(candidate),
            A::ChooseEffectTarget { target, .. } => self.target(target),
            A::FinishEffectSelection { .. } if g.can_finish => {
                return Some(format!("Finish {group} for {name}"))
            }
            _ => return None,
        };
        Some(format!("{verb} {pick} for {name} ({group})"))
    }

    fn label(&self, action: &A, index: usize) -> String {
        if let Some(label) = self.escape_payment(action) {
            return label;
        }
        let actor = self.observation.acting_player;
        let context = &self.observation.projection.surface.engine_context;
        let card = |source: &Card| self.card(source);
        let list = |items: &[Card]| items.iter().map(card).collect::<Vec<_>>().join(", ");
        let effect = |source: &Card| {
            context
                .pending_effect
                .as_ref()
                .filter(|p| p.source.as_ref() == Some(source))
                .and_then(|p| p.choice.as_ref())
        };
        match action {
            A::Pass { .. } => "Pass priority".into(),
            A::ChooseLondonMulligan {
                mulligan_count,
                mulligan,
                ..
            } => format!(
                "{} (mulligans taken: {mulligan_count})",
                answer(*mulligan, "Mulligan", "Keep")
            ),
            A::ChooseLondonBottom {
                card: chosen,
                remaining,
                ..
            } => format!(
                "Put {} on the bottom ({remaining} left to pick)",
                card(chosen)
            ),
            A::PlayLand { source, .. } => format!("Play {}", card(source)),
            A::CastSpell { source, .. } => {
                let origin = match source.zone {
                    Zone::Graveyard => " from the graveyard",
                    Zone::Exile => " from exile",
                    _ => "",
                };
                format!("Begin casting {}{origin}", card(source))
            }
            A::PlotSpell { source, .. } => format!("Plot {}", card(source)),
            A::TurnFaceUp { source, .. } => format!("Turn {} face up", card(source)),
            A::ActivateManaAbility {
                source,
                mana_choice,
                cost_target,
                ..
            } => {
                let name = card(source);
                if self.visible(source) && cost_target.as_ref().is_none_or(|c| self.visible(c)) {
                    // Reuse only the validated printed mana branch. Academy's
                    // counting rule is independent of the engine's mana limit.
                    if crate::card_def::CARD_DEFS
                        .get(usize::from(source.card_db_id))
                        .is_some_and(|d| d.name == "Tolarian Academy")
                        && mana_choice.is_none_or(|choice| choice == ManaColor::U)
                    {
                        return format!("Tap {name} for {{U}} per artifact you control");
                    }
                    if let Ok(text) = labels::label(action, self.observation, self.handles, actor) {
                        let granted = self.facts.granted_taps.get(&index);
                        return granted.cloned().unwrap_or(text);
                    }
                }
                let choice =
                    mana_choice.map_or(String::new(), |c| format!(" ({{{}}})", labels::color(c)));
                let payment = cost_target
                    .as_ref()
                    .map_or(String::new(), |c| format!(" using {}", card(c)));
                format!("Use mana ability of {name}{choice}{payment}")
            }
            A::ActivateReplacedManaAbilityV1 {
                source,
                ability,
                cost_target,
                ..
            } => {
                use crate::engine::ReplacedManaAbilityV1::{Printed, Restricted};
                // The color identifies the ability before replacement.
                let (kind, original) = match ability {
                    Printed(c) => ("printed", *c),
                    Restricted(c) => ("restricted", *c),
                };
                let payment = cost_target.as_ref().map_or(String::new(), |target| {
                    format!(", paying with {}", card(target))
                });
                format!(
                    "Tap {} using its {kind} {{{}}} ability{payment} (mana replaced)",
                    card(source),
                    labels::color(original)
                )
            }
            A::ActivateLandTypeManaV1 {
                source,
                mana_choice,
                ..
            } => format!(
                "Tap {} for {{{}}} with its land type ability",
                card(source),
                labels::color(*mana_choice)
            ),
            A::ActivateManaAbilityWithTwoCostTargetsV1 {
                source,
                mana_choice,
                cost_targets,
                ..
            } => format!(
                "Tap {} for {{{}}} with {}",
                list(cost_targets),
                labels::color(*mana_choice),
                card(source)
            ),
            A::ActivateAbility { source, .. } => {
                let detail = self
                    .facts
                    .activations
                    .get(index)
                    .and_then(Option::as_deref)
                    .unwrap_or("ability");
                format!("Activate {}, {detail}", card(source))
            }
            A::ChooseCastMode { source, mode, .. } => {
                let route = match mode {
                    CastMode::Normal => "Normal",
                    CastMode::Alternative => "Alternative",
                };
                let cost = self
                    .definition(source)
                    .and_then(|def| facts::cast_cost(def, *mode))
                    .map_or(String::new(), |text| format!(" ({text})"));
                format!("{route} cost for {}{cost}", card(source))
            }
            A::ChooseKicker { source, pay, .. } | A::ChooseDivineKickerV44 { source, pay, .. } => {
                let cost = self
                    .definition(source)
                    .and_then(|d| d.kicker_cost)
                    .map_or(String::new(), |m| format!(" {}", labels::mana(m)));
                format!(
                    "{} kicker{cost} for {}",
                    answer(*pay, "Pay", "Decline"),
                    card(source)
                )
            }
            A::ChooseSpellMode {
                source,
                mode_index,
                mode_count,
                ..
            } => {
                let text = if self.facts.mightstone && *mode_count == 2 {
                    Some(answer(
                        *mode_index == 0,
                        "Draw two cards",
                        "Give a creature -5/-5 this turn",
                    ))
                } else if context
                    .pending_cast
                    .as_ref()
                    .is_some_and(|p| p.source.as_ref() == Some(source))
                {
                    self.definition(source)
                        .and_then(|def| modes::spell(def, *mode_index, *mode_count))
                } else {
                    None
                };
                let text = text.unwrap_or_else(|| {
                    format!("choice {} of {mode_count}", u16::from(*mode_index) + 1)
                });
                format!("{}: {text}", card(source))
            }
            A::ChooseTarget {
                source,
                target,
                remaining,
                ..
            } => format!(
                "Target {} with {} ({remaining} left to pick)",
                self.target(target),
                card(source)
            ),
            A::FinishTargetSelection {
                source,
                selected_count,
                ..
            } => format!(
                "Finish choosing targets for {} ({selected_count} chosen)",
                card(source)
            ),
            A::FinishDivineTargetsV44 {
                source,
                selected_count,
                ..
            } => format!(
                "Finish choosing targets for {} ({selected_count} chosen)",
                card(source)
            ),
            A::ChooseDivineTargetV44 {
                source,
                target,
                kicked,
                selected_count,
                ..
            } => format!(
                "Target {} with {}{} ({selected_count} chosen)",
                card(target),
                answer(*kicked, "kicked ", ""),
                card(source)
            ),
            A::ChooseCostTarget {
                source,
                cost_kind,
                candidate,
                remaining,
                ..
            } => {
                let verb = match cost_kind {
                    CostKind::SacrificeLands
                    | CostKind::SacrificePermanents
                    | CostKind::SacrificeCreatures
                    | CostKind::SacrificeArtifacts => "Sacrifice",
                    CostKind::DiscardCards => "Discard",
                    CostKind::ExileFromGraveyard
                    | CostKind::ExileFromHandV1
                    | CostKind::ExileCraftMaterial => "Exile",
                    CostKind::TapPermanents => "Tap",
                    CostKind::ReturnPermanentsToHand => "Return to hand",
                    CostKind::PayLife => "Pay life for",
                    CostKind::RemoveCounters => "Remove counters from",
                    CostKind::PutCounters => "Put counters on",
                    CostKind::ChooseCreatureOrRevealCreature if candidate.zone == Zone::Hand => {
                        "Reveal"
                    }
                    CostKind::ChooseCreatureOrRevealCreature => "Choose",
                };
                format!(
                    "{verb} {}{} for {} ({remaining} left to pick)",
                    card(candidate),
                    match cost_kind {
                        CostKind::ExileFromHandV1 => " from hand",
                        CostKind::ExileFromGraveyard => " from your graveyard",
                        _ => "",
                    },
                    card(source)
                )
            }
            A::ChooseOptionalCostUse { use_cost, .. } => answer(
                *use_cost,
                "Pay the optional cost",
                "Decline the optional cost",
            ),
            A::ChooseOptionalCostWhich { choice, .. } => match choice {
                OptionalCostChoice::Decline => "Decline payment",
                OptionalCostChoice::Discard => "Discard",
                OptionalCostChoice::SacrificeLand => "Sacrifice land",
                OptionalCostChoice::ReturnPermanent => "Return a permanent to hand",
            }
            .into(),
            A::Discard { cards, .. } => {
                let progress = self
                    .observation
                    .projection
                    .surface
                    .surface_context
                    .private_discard
                    .as_ref()
                    .map_or(String::new(), |d| {
                        format!(" ({} left to pick)", d.remaining_needed)
                    });
                format!("Discard {}{progress}", list(cards))
            }
            A::ChooseMadnessCast {
                card: chosen,
                cast_it,
                ..
            } => format!(
                "{} {}",
                answer(*cast_it, "Cast for madness:", "Decline madness for"),
                card(chosen)
            ),
            A::ChooseEffectOption {
                source,
                option_index,
                option_count,
                ..
            } => {
                if let Some(text) = self.number(source, *option_index) {
                    return format!("{}: {text}", card(source));
                }
                // These words are bound to this exact public issuer, which
                // can be a historical activation from an opponent's hand.
                if let Some(text) = self.facts.option(source, *option_index) {
                    if source.zone == Zone::Library {
                        // Only the selected Mox can have library option facts.
                        return format!("{}: {text}", crate::eternal_legacy_e7a_v1::MOX_DIAMOND);
                    }
                    if let Ok(name) = self.handles.name(source) {
                        return format!("{name}: {text}");
                    }
                }
                let name = card(source);
                if self.visible(source) {
                    if let Some(PendingEffectChoiceSemanticV4::Options {
                        creature_options: Some(options),
                        player,
                        option_count: count,
                        ..
                    }) = effect(source)
                    {
                        if *player == actor && count == option_count {
                            if let Some(option) = options.get(usize::from(*option_index)) {
                                return format!("{name}: {}", option.label());
                            }
                        }
                    }
                }
                format!(
                    "{name}: option {} of {option_count}",
                    u32::from(*option_index) + 1
                )
            }
            A::ChooseEffectNumber {
                source,
                number: 0,
                minimum: 0,
                maximum: 0,
                ..
            } if context
                .pending_cast
                .as_ref()
                .is_some_and(|p| p.source.as_ref() == Some(source))
                && self
                    .definition(source)
                    .is_some_and(crate::eternal_pauper_e8b_v1::is_spliceable_arcane) =>
            {
                format!("{}: Do not splice", card(source))
            }
            A::ChooseEffectNumber {
                source,
                number,
                minimum,
                maximum,
                ..
            } => match self.number(source, 0) {
                Some(text) => format!("{}: {text}", card(source)),
                None => format!(
                    "Choose {number} for {} ({minimum} to {maximum})",
                    card(source)
                ),
            },
            A::ChooseFullRangeCastXValueV59 {
                source, x_value, ..
            } => format!("{}: X = {x_value}", card(source)),
            A::ChooseEffectColor {
                source, color: c, ..
            } => format!("Choose {} for {}", color(*c), card(source)),
            A::ChooseEffectBoolean { source, value, .. } => {
                let text = match effect(source) {
                    Some(PendingEffectChoiceSemanticV4::Boolean {
                        purpose: BooleanChoicePurposeV4::Shuffle,
                        ..
                    }) => answer(*value, "Shuffle", "Do not shuffle"),
                    Some(PendingEffectChoiceSemanticV4::Boolean {
                        purpose: BooleanChoicePurposeV4::PayCost,
                        ..
                    }) => answer(*value, "Pay", "Decline payment"),
                    _ => answer(*value, "Yes", "No"),
                };
                format!("{}: {text}", card(source))
            }
            A::ChooseEffectTarget {
                source,
                target,
                selected_count,
                min_targets,
                max_targets,
                ..
            } => {
                use TargetSelectionPurposeV4 as P;
                let verb = match effect(source) {
                    Some(PendingEffectChoiceSemanticV4::Targets { purpose, .. }) => match purpose {
                        P::EffectTargets => "Target",
                        P::CostPayment => "Use to pay:",
                        P::DamageDivision => "Assign damage to",
                        P::LibraryOrder => "Pick next:",
                        P::SearchResult => "Find",
                        _ => "Select",
                    },
                    _ => "Select",
                };
                format!("{verb} {} for {} ({selected_count} selected, choose {min_targets} to {max_targets})",self.target(target),card(source))
            }
            A::FinishEffectSelection {
                source,
                selected_count,
                ..
            } => format!(
                "Finish selection for {} ({selected_count} chosen)",
                card(source)
            ),
            A::ChooseSpellCopyPayment { source, pay, .. } => format!(
                "{} to copy {}",
                answer(*pay, "Attempt payment", "Decline payment"),
                card(source)
            ),
            A::ChooseSpellCopyRetarget {
                source,
                change_target,
                ..
            } => format!(
                "{} for the copy of {}",
                answer(*change_target, "Choose a new target", "Keep the target"),
                card(source)
            ),
            A::ChooseAttackerInclusion {
                attacker, include, ..
            } => format!(
                "{} {}",
                answer(*include, "Attack with", "Do not attack with"),
                card(attacker)
            ),
            A::ChooseAttackTarget {
                attacker, target, ..
            } => format!("Attack {} with {}", self.target(target), card(attacker)),
            A::ChooseBlockerInclusion {
                attacker,
                blocker,
                include,
                ..
            } => format!(
                "{} {} with {}",
                answer(*include, "Block", "Do not block"),
                card(attacker),
                card(blocker)
            ),
            A::DeclareAttackers { attackers, .. } if attackers.is_empty() => {
                "Declare no attackers".into()
            }
            A::DeclareAttackers { attackers, .. } => format!("Attack with {}", list(attackers)),
            A::DeclareBlockersForAttacker {
                attacker, blockers, ..
            } if blockers.is_empty() => format!("No blocks for {}", card(attacker)),
            A::DeclareBlockersForAttacker {
                attacker, blockers, ..
            } => format!("Block {} with {}", card(attacker), list(blockers)),
            A::ChooseCombatDamageRange {
                source,
                recipient,
                minimum,
                maximum,
                split_at,
                upper_half,
                ..
            } => {
                let (lo, hi) = if *upper_half {
                    (split_at.saturating_add(1), *maximum)
                } else {
                    (*minimum, *split_at)
                };
                let damage = if lo == hi {
                    lo.to_string()
                } else {
                    format!("{lo} to {hi}")
                };
                format!(
                    "Assign {damage} damage from {} to {}",
                    card(source),
                    self.target(recipient)
                )
            }
            A::ChooseLegendPermanent { keep, .. } => format!("Keep {}", card(keep)),
            A::OrderTriggers {
                pending_sources,
                order,
                ..
            } => {
                let stack = order
                    .iter()
                    .map(|&i| self.trigger(i, pending_sources.get(i)))
                    .collect::<Vec<_>>()
                    .join(", then ");
                format!("Bottom to top: {stack}")
            }
            A::ChooseTriggerOrderNext {
                source,
                trigger_index,
                ordered_prefix,
                pending_count,
                ..
            } => format!(
                "Place {} next ({} of {pending_count})",
                self.trigger(*trigger_index, Some(source)),
                ordered_prefix.len() + 1
            ),
            A::ChooseEntryColorV36 { color: c, .. } => format!("Choose {} as it enters", color(*c)),
            A::ChooseEntryCreatureTypeV60 { creature_type, .. } => {
                format!("Choose {}", creature_type.canonical_name())
            }
            A::ChooseMeddlingMageNameV1 {
                group, option_text, ..
            } => format!(
                "{} {option_text}",
                answer(group.is_none(), "Choose letter", "Name")
            ),
            A::ChooseTextColorWordV1 {
                from,
                color: c,
                target,
                ..
            } => match from {
                Some(old) => format!(
                    "Replace {} with {} on {}",
                    color(*old),
                    color(*c),
                    self.target(target)
                ),
                None => format!("Replace {} on {}", color(*c), self.target(target)),
            },
            // Rejected by the session and again at the menu boundary.
            A::Ambiguous { .. } => "Invalid action".into(),
        }
    }
}

#[cfg(test)]
mod census;
#[cfg(test)]
mod tests;
