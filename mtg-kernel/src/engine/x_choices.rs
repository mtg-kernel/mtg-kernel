//! One ordered domain for issuing, consuming and displaying numeric options.
//! Casts may skip values. A dense menu index is never itself a cast X.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Mana,
    Life,
    Kicker,
    Replicate,
    Multikicker,
    Discard,
    Loyalty,
    PayAndDraw,
}

pub(super) enum Stage<'a> {
    Cast(&'a GameState, &'a card_def::CardDef, &'a PendingCast),
    Mana(
        &'a GameState,
        &'a PendingActivation,
        &'a ActivatedAbilityDef,
    ),
    Loyalty(&'a GameState, ObjectId),
    Draw(u16),
}

pub(super) fn staged_x_options_v1(stage: Stage<'_>) -> Option<(Kind, PayableCastX)> {
    let (kind, maximum) = match stage {
        Stage::Cast(state, def, pending) => {
            // The caller has already handled any splice-code menu.
            let kind = match CastXCost::of(def, pending.kicked == Some(true)) {
                CastXCost::Life => Kind::Life,
                CastXCost::Mana => Kind::Mana,
                CastXCost::Additional
                    if crate::eternal_cards_v1::replicate_cost(def.name).is_some() =>
                {
                    Kind::Replicate
                }
                CastXCost::Additional
                    if crate::eternal_cube_c2c_v1::multikicker_cost(def.name).is_some() =>
                {
                    Kind::Multikicker
                }
                CastXCost::Additional
                    if crate::eternal_premodern_p1b_v1::statics::announces_discard_x(def) =>
                {
                    Kind::Discard
                }
                CastXCost::Additional => Kind::Kicker,
            };
            return Some((kind, payable_cast_x(def, pending, state)?));
        }
        Stage::Mana(state, pending, ability) => (
            Kind::Mana,
            u16::from(maximum_activation_mana_x_v1(state, pending, ability)?),
        ),
        Stage::Loyalty(state, source) => (
            Kind::Loyalty,
            crate::planeswalker_v1::loyalty(state, source)
                .unwrap_or(0)
                .min(u32::from(u8::MAX)) as u16,
        ),
        Stage::Draw(maximum) => (Kind::PayAndDraw, maximum),
    };
    Some((
        kind,
        PayableCastX {
            lower: 0..u32::from(maximum) + 1,
            upper: 0..0,
        },
    ))
}

pub(crate) fn draw_amounts(maximum: u16) -> impl Iterator<Item = u16> {
    let (_, options) =
        staged_x_options_v1(Stage::Draw(maximum)).expect("draw domain includes zero");
    options.lower.map(|n| n as u16)
}
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn display(
    state: &GameState,
    actions: &[crate::rl::ActionSemanticV1],
) -> Option<(Kind, Vec<u16>)> {
    use crate::rl::{ActionSemanticV1 as A, PlayerSeatV1};
    let (actor, source, count) = match actions.first()? {
        A::ChooseEffectOption {
            actor,
            source,
            option_count,
            ..
        } => (*actor, source, *option_count),
        A::ChooseEffectNumber {
            actor,
            source,
            number: 0,
            minimum: 0,
            maximum: 0,
        } => (*actor, source, 1),
        _ => return None,
    };
    if usize::from(count) != actions.len()
        || state.engine.pending_land_play.is_some()
        || state.engine.pending_spell_copy.is_some()
        || crate::eternal_cards_v1::e3::entry_choice_decision(state).is_some()
    {
        return None;
    }
    let matches = |player: PlayerId, id: ObjectId| {
        PlayerSeatV1::from(player) == actor
            && crate::rl::card_ref(state, id).as_ref().ok() == Some(source)
    };
    let ability;
    let stage = if let Some(p) = &state.engine.pending_cast {
        if !matches(p.controller, p.spell)
            || pending_cast_action_stage(state, p).ok()? != PendingCastActionStage::ChooseXValue
        {
            return None;
        }
        let def = card_def::CARD_DEFS.get(usize::from(p.source_contract.card_def))?;
        if payable_splice_codes(def, p, state).is_some() {
            return None;
        }
        Stage::Cast(state, def, p)
    } else if let Some(p) = &state.engine.pending_activation {
        if !matches(p.controller, p.source) {
            return None;
        }
        match pending_activation_action_stage(state, p).ok()? {
            PendingActivationActionStage::ChooseManaX => {
                ability = resolved_pending_activated_ability(state, p)?;
                Stage::Mana(state, p, &ability)
            }
            PendingActivationActionStage::ChooseLoyaltyX => Stage::Loyalty(state, p.source),
            _ => return None,
        }
    } else {
        let pending = state.engine.pending_effect.as_ref()?;
        let effect::PendingEffectChoice::ChooseOption {
            player,
            options,
            purpose: effect::EffectOptionChoicePurpose::PayGenericDrawV1 { maximum, .. },
            ..
        } = pending.choice.as_ref()?
        else {
            return None;
        };
        if !matches(*player, pending.resolving_item.source) || options.len() != actions.len() {
            return None;
        }
        Stage::Draw(*maximum)
    };
    let (kind, values) = staged_x_options_v1(stage)?;
    (values.len() == actions.len()).then(|| (kind, values.values().collect()))
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn activation_mana_x_matches_each_fiend_artisan_payment() {
    use super::fiend_artisan_v1_tests::{cast, finish, mature, paid, ready};
    let player = PlayerId::P0;
    let mut state = ready(player, "Forest");
    let source = paid(&mut state, player);
    cast(
        &mut state,
        player,
        "Llanowar Elves",
        (false, 0, false),
        &[],
        None,
        1,
    );
    finish(&mut state);
    mature(&mut state, player, source);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
    let Decision::ChooseEffectOption { option_count, .. } = advance_until_decision(&mut state)
    else {
        panic!("missing mana X")
    };
    let pending = state.engine.pending_activation.as_ref().unwrap();
    let ability = resolved_pending_activated_ability(&state, pending).unwrap();
    let (kind, options) = staged_x_options_v1(Stage::Mana(&state, pending, &ability)).unwrap();
    assert!(kind == Kind::Mana);
    assert_eq!(options.len(), usize::from(option_count));
    for (index, x) in options.values().enumerate() {
        let mut selected = state.clone();
        step(&mut selected, Action::ChooseEffectOption(index as u16)).unwrap();
        assert_eq!(
            selected.engine.pending_activation.unwrap().mana_x_v1,
            Some(x as u8)
        );
    }
}
