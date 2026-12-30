use mtg_kernel::card_def::{CardType, CARD_DEFS};
use mtg_kernel::effect::{
    EffectBooleanChoicePurpose, EffectOp, EffectOptionChoicePurpose, EffectTargetSelectionPurpose,
    PendingEffectChoice,
};
use mtg_kernel::engine::{CastMode, CostKind, OptionalCostChoice};
use mtg_kernel::ids::ObjectId;
use mtg_kernel::rl::{ActionSemanticV1, CardStableRefV1, TargetRefV1};
use mtg_kernel::state::{GameState, UndercityRoomV1, Zone};
use serde_json::{json, Value};

use super::{seat, Cards};

fn name(card: &CardStableRefV1, state: &GameState, cards: &mut Cards) -> &'static str {
    if card.zone == Zone::Library {
        return "a card in the library";
    }
    let id = ObjectId(card.arena_id);
    if state
        .objects
        .try_get(id)
        .is_some_and(|object| object.v4.face_down_v1.is_some())
    {
        return cards.face_down();
    }
    if mtg_kernel::card_def::CARD_DEFS
        .get(usize::from(card.card_db_id))
        .is_none()
    {
        return "a card";
    }
    cards.printed(card.card_db_id)
}

fn target_name(
    target: &TargetRefV1,
    state: &GameState,
    cards: &mut Cards,
    targets: &mut Vec<String>,
) -> String {
    if let TargetRefV1::Player { player } = target {
        targets.push(format!("seat:{}", seat(*player)));
        return format!("Player {}", seat(*player) + 1);
    }
    let label: String = match target {
        TargetRefV1::Player { .. } => unreachable!(),
        TargetRefV1::Object { object } => name(object, state, cards).into(),
        TargetRefV1::StackItem { source, kind, .. } => {
            let name = name(source, state, cards);
            match kind {
                mtg_kernel::rl::StackItemKindV2::Spell => name.into(),
                _ => format!("{name} ability"),
            }
        }
    };
    targets.push(label.clone());
    label
}

fn pending_choice(state: &GameState) -> Option<&PendingEffectChoice> {
    state.engine.pending_effect.as_ref()?.choice.as_ref()
}

fn describe_effect(effect: &EffectOp) -> Option<String> {
    let text = match effect {
        EffectOp::RevealTopAndPartitionByType { card_type, .. } => {
            let card_type = match card_type {
                CardType::Creature => "creature",
                CardType::Land => "land",
                CardType::Artifact => "artifact",
                CardType::Enchantment => "enchantment",
                CardType::Instant => "instant",
                CardType::Sorcery => "sorcery",
                CardType::Planeswalker => "planeswalker",
            };
            format!("choose {card_type}")
        }
        EffectOp::DestroyObject { .. } => "destroy the target permanent".into(),
        EffectOp::CounterTargetUnlessPaysGeneric { generic, .. } => {
            format!("counter the target spell unless its controller pays {{{generic}}}")
        }
        EffectOp::MoveObject {
            to_zone: Zone::Exile,
            ..
        } => "exile the target".into(),
        EffectOp::MoveObject {
            to_zone: Zone::Hand,
            ..
        } => "return the target to its owner's hand".into(),
        EffectOp::DealDamage { amount, .. } => format!("deal {amount} damage"),
        EffectOp::DrawCards { count: 1, .. } => "draw a card".into(),
        EffectOp::DrawCards { count, .. } => format!("draw {count} cards"),
        EffectOp::Sequence(steps) if steps.is_empty() => "do nothing".into(),
        EffectOp::Sequence(steps) => steps
            .iter()
            .map(describe_effect)
            .collect::<Option<Vec<_>>>()?
            .join(", then "),
        _ => return None,
    };
    Some(text)
}

fn option_label(state: &GameState, index: u16) -> Option<String> {
    let PendingEffectChoice::ChooseOption {
        options, purpose, ..
    } = pending_choice(state)?
    else {
        return None;
    };
    match purpose {
        EffectOptionChoicePurpose::UndercityRoute { legal_rooms, .. } => {
            use UndercityRoomV1::*;
            let room = match legal_rooms.get(usize::from(index))? {
                SecretEntrance => "Secret Entrance",
                Forge => "Forge",
                LostWell => "Lost Well",
                Trap => "Trap!",
                Arena => "Arena",
                Stash => "Stash",
                Archives => "Archives",
                Catacombs => "Catacombs",
                ThroneOfTheDeadThree => "Throne of the Dead Three",
            };
            Some(format!("enter {room}"))
        }
        EffectOptionChoicePurpose::SurveilTopCard { .. } => Some(
            if index == 0 {
                "leave the top card in place"
            } else {
                "put the top card into the graveyard"
            }
            .into(),
        ),
        _ => describe_effect(options.get(usize::from(index))?),
    }
}

fn boolean_label(state: &GameState, accept: bool) -> Option<String> {
    let PendingEffectChoice::ChooseBoolean { purpose, .. } = pending_choice(state)? else {
        return None;
    };
    match purpose {
        EffectBooleanChoicePurpose::CounterUnlessPaysGeneric { generic, .. }
        | EffectBooleanChoicePurpose::CounterTargetUnlessPaysGeneric { generic, .. } => {
            Some(if accept {
                format!("pay {{{generic}}}")
            } else {
                "let the spell be countered".into()
            })
        }
        EffectBooleanChoicePurpose::ShuffleLibrary { .. } => Some(
            if accept {
                "shuffle your library"
            } else {
                "keep your library order"
            }
            .into(),
        ),
        EffectBooleanChoicePurpose::LookAtTopMayRevealThen { .. } => Some(
            if accept {
                "reveal the top card"
            } else {
                "keep the top card hidden"
            }
            .into(),
        ),
        _ => None,
    }
}

pub(super) fn describe(
    action: &ActionSemanticV1,
    state: &GameState,
    cards: &mut Cards,
    index: usize,
) -> Value {
    use ActionSemanticV1::*;
    let mut source_name = None;
    let mut targets = Vec::new();
    let mut source = |card| {
        let text = name(card, state, cards);
        source_name = Some(text);
        text
    };
    let (kind, label) = match action {
        Pass { .. } => ("pass", "Pass".into()),
        PlayLand { source: card, .. } => ("play_land", format!("Play {}", source(card))),
        CastSpell { source: card, .. } => ("cast_spell", format!("Cast {}", source(card))),
        PlotSpell { source: card, .. } => ("plot_spell", format!("Plot {}", source(card))),
        ActivateManaAbility {
            source: card,
            mana_choice,
            cost_target,
            ..
        } => {
            let card = source(card);
            let mana = mana_choice
                .map(|color| format!(" for {{{color:?}}}"))
                .unwrap_or_default();
            let payment = cost_target
                .as_ref()
                .map(|target| {
                    let target = name(target, state, cards);
                    targets.push(target.into());
                    format!(" and {target}")
                })
                .unwrap_or_default();
            (
                "activate_mana_ability",
                format!("Tap {card}{payment}{mana}"),
            )
        }
        ActivateAbility { source: card, .. } => (
            "activate_ability",
            format!("Activate {}'s ability", source(card)),
        ),
        ChooseTarget {
            source: card,
            target,
            ..
        } => {
            let card = source(card);
            let target = target_name(target, state, cards, &mut targets);
            let label = format!("Target {target} with {card}");
            ("choose_target", label)
        }
        ChooseEffectTarget {
            source: card,
            target,
            selected_count,
            ..
        } => {
            let card = source(card);
            if let (
                Some(PendingEffectChoice::SelectTargets {
                    purpose:
                        EffectTargetSelectionPurpose::OrderRevealedIntoGraveyard {
                            original_prefix, ..
                        },
                    ..
                }),
                TargetRefV1::Object { object },
            ) = (pending_choice(state), target)
            {
                let id = ObjectId(object.arena_id);
                let revealed = if original_prefix.iter().any(|binding| binding.object == id) {
                    cards.visible(state, id)
                } else {
                    "a revealed card"
                };
                targets.push(revealed.into());
                (
                    "reveal_order",
                    format!(
                        "Order {revealed} for {card}'s mill ({} of {})",
                        selected_count + 1,
                        original_prefix.len()
                    ),
                )
            } else {
                let target = target_name(target, state, cards, &mut targets);
                (
                    "choose_effect_target",
                    format!("Choose {target} for {card}"),
                )
            }
        }
        ChooseCostTarget {
            source: card,
            cost_kind,
            candidate,
            ..
        } => {
            let card = source(card);
            let target = name(candidate, state, cards);
            targets.push(target.into());
            let payment = match cost_kind {
                CostKind::SacrificeLands
                | CostKind::SacrificePermanents
                | CostKind::SacrificeCreatures
                | CostKind::SacrificeArtifacts => format!("Sacrifice {target}"),
                CostKind::DiscardCards => format!("Discard {target}"),
                CostKind::ExileFromGraveyard => format!("Exile {target} from your graveyard"),
                CostKind::TapPermanents => format!("Tap {target}"),
                CostKind::ReturnPermanentsToHand => format!("Return {target} to its owner's hand"),
                CostKind::PayLife => "Pay life".into(),
                CostKind::RemoveCounters => format!("Remove counters from {target}"),
                CostKind::PutCounters => format!("Put counters on {target}"),
                CostKind::ChooseCreatureOrRevealCreature if candidate.zone == Zone::Hand => {
                    format!("Reveal {target}")
                }
                CostKind::ChooseCreatureOrRevealCreature => format!("Choose {target}"),
                CostKind::ExileCraftMaterial => format!("Exile {target} as craft material"),
                CostKind::ExileFromHandV1 => format!("Exile {target} from your hand"),
            };
            ("choose_cost_target", format!("{payment} to pay for {card}"))
        }
        ChooseCastMode {
            source: card, mode, ..
        } => {
            let mode = match mode {
                CastMode::Normal => "its printed mana cost",
                CastMode::Alternative => "its alternative cost",
            };
            (
                "choose_cast_mode",
                format!("Cast {} for {mode}", source(card)),
            )
        }
        ChooseKicker {
            source: card, pay, ..
        } => {
            let card = source(card);
            (
                "choose_kicker",
                if *pay {
                    format!("Kick {card}")
                } else {
                    format!("Cast {card} without kicker")
                },
            )
        }
        ChooseSpellMode {
            source: card,
            mode_index,
            ..
        } => {
            let text = CARD_DEFS.get(usize::from(card.card_db_id)).and_then(|def| {
                match (def.bestow.is_some(), *mode_index) {
                    (true, 0) => Some("cast it as a creature".into()),
                    (true, 1) => Some("cast it for its bestow cost".into()),
                    _ => def
                        .printed_mode_effect(*mode_index)
                        .as_ref()
                        .and_then(describe_effect),
                }
            });
            let card = source(card);
            let label = match text {
                Some(text) => format!("For {card}, {text}"),
                None => format!("Choose mode {} for {card}", mode_index + 1),
            };
            ("choose_spell_mode", label)
        }
        ChooseEffectOption {
            source: card,
            option_index,
            ..
        } => {
            let card = source(card);
            let label = match option_label(state, *option_index) {
                Some(text) => format!("For {card}, {text}"),
                None => format!("Choose option {} for {card}", option_index + 1),
            };
            ("choose_effect_option", label)
        }
        FinishEffectSelection { source: card, .. } | FinishTargetSelection { source: card, .. } => {
            (
                "finish_selection",
                format!("Finish choosing for {}", source(card)),
            )
        }
        ChooseEffectColor {
            source: card,
            color,
            ..
        } => (
            "choose_effect_color",
            format!("Choose {{{color:?}}} for {}", source(card)),
        ),
        ChooseEffectNumber {
            source: card,
            number,
            ..
        } => (
            "choose_effect_number",
            format!("Choose {number} for {}", source(card)),
        ),
        ChooseEffectBoolean {
            source: card,
            value,
            ..
        } => {
            let card = source(card);
            let label = match boolean_label(state, *value) {
                Some(text) => format!("For {card}, {text}"),
                None if *value => format!("Accept {card}"),
                None => format!("Decline {card}"),
            };
            ("choose_effect_boolean", label)
        }
        ChooseOptionalCostUse { use_cost, .. } => (
            "choose_optional_cost_use",
            if *use_cost {
                "Pay the additional cost"
            } else {
                "Skip the additional cost"
            }
            .into(),
        ),
        ChooseOptionalCostWhich { choice, .. } => {
            let label = match choice {
                OptionalCostChoice::Decline => "Decline to pay",
                OptionalCostChoice::Discard => "Discard a card",
                OptionalCostChoice::SacrificeLand => "Sacrifice a land",
                OptionalCostChoice::ReturnPermanent => "Return a permanent to its owner's hand",
            };
            ("choose_optional_cost_which", label.into())
        }
        ChooseSpellCopyPayment {
            source: card, pay, ..
        } => (
            "choose_spell_copy_payment",
            format!(
                "{} to copy {}",
                if *pay { "Pay" } else { "Decline to pay" },
                source(card)
            ),
        ),
        ChooseSpellCopyRetarget {
            source: card,
            change_target,
            ..
        } => (
            "choose_spell_copy_retarget",
            format!(
                "{} targets for {}",
                if *change_target { "Change" } else { "Keep" },
                source(card)
            ),
        ),
        ChooseMadnessCast { card, cast_it, .. } => (
            "choose_madness_cast",
            format!(
                "{} {}",
                if *cast_it {
                    "Cast with madness"
                } else {
                    "Decline to cast"
                },
                source(card)
            ),
        ),
        Discard {
            cards: discarded, ..
        } => {
            let names: Vec<_> = discarded
                .iter()
                .map(|card| name(card, state, cards))
                .collect();
            ("discard", format!("Discard {}", names.join(", ")))
        }
        DeclareAttackers { attackers, .. } => {
            targets.extend(
                attackers
                    .iter()
                    .map(|card| name(card, state, cards).to_owned()),
            );
            let label = match targets.as_slice() {
                [] => "Do not attack".into(),
                [card] => format!("Attack with {card}"),
                _ => format!("Attack with {} creatures", targets.len()),
            };
            ("declare_attackers", label)
        }
        DeclareBlockersForAttacker {
            attacker, blockers, ..
        } => {
            let attacker = source(attacker);
            targets.extend(
                blockers
                    .iter()
                    .map(|card| name(card, state, cards).to_owned()),
            );
            let label = if targets.is_empty() {
                format!("Let {attacker} through")
            } else {
                format!("Block {attacker} with {}", targets.join(", "))
            };
            ("declare_blockers", label)
        }
        ChooseAttackerInclusion {
            attacker, include, ..
        } => (
            "choose_attacker",
            format!(
                "{} {}",
                if *include { "Attack with" } else { "Hold back" },
                source(attacker)
            ),
        ),
        ChooseBlockerInclusion {
            attacker,
            blocker,
            include,
            ..
        } => {
            let blocker = source(blocker);
            let attacker = name(attacker, state, cards);
            targets.push(attacker.into());
            let label = if *include {
                format!("Block {attacker} with {blocker}")
            } else {
                format!("Keep {blocker} from blocking {attacker}")
            };
            ("choose_blocker", label)
        }
        ChooseAttackTarget {
            attacker, target, ..
        } => {
            let attacker = source(attacker);
            let target = target_name(target, state, cards, &mut targets);
            let label = format!("Attack {target} with {attacker}");
            ("choose_attack_target", label)
        }
        OrderTriggers {
            pending_sources,
            order,
            ..
        } => {
            let names: Vec<_> = order
                .iter()
                .filter_map(|&i| pending_sources.get(i))
                .map(|card| name(card, state, cards))
                .collect();
            (
                "order_triggers",
                format!("Stack triggers: {}", names.join(", then ")),
            )
        }
        ChooseCombatDamageRange {
            source: card,
            recipient,
            split_at,
            upper_half,
            ..
        } => {
            let card = source(card);
            let target = target_name(recipient, state, cards, &mut targets);
            let bound = if *upper_half {
                format!("more than {split_at}")
            } else {
                format!("up to {split_at}")
            };
            let label = format!("Assign {bound} damage from {card} to {target}");
            ("choose_combat_damage", label)
        }
        ChooseLegendPermanent { keep, .. } => ("choose_legend", format!("Keep {}", source(keep))),
        ChooseEntryColorV36 { color, .. } => (
            "choose_entry_color",
            format!("Choose {{{color:?}}} as the permanent enters"),
        ),
        ChooseFullRangeCastXValueV59 {
            source: card,
            x_value,
            ..
        } => (
            "choose_x_value",
            format!("Choose X = {x_value} for {}", source(card)),
        ),
        TurnFaceUp { source: card, .. } => {
            ("turn_face_up", format!("Turn {} face up", source(card)))
        }
        _ => ("choose_option", format!("Choose option {}", index + 1)),
    };
    let mut row = json!({"index":index,"kind":kind,"label":label});
    if let Some(card) = source_name {
        if card != "a card in the library" && card != "a card" {
            row["card"] = json!(card);
        }
    }
    if !targets.is_empty() {
        row["targets"] = json!(targets);
    }
    row
}
