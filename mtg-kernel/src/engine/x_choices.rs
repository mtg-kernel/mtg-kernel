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
        Stage::Mana(state, pending, ability) => {
            let options = payable_activation_mana_x_v1(state, pending, ability)?;
            return Some((Kind::Mana, options));
        }
        Stage::Loyalty(state, source) => (
            Kind::Loyalty,
            crate::planeswalker_v1::loyalty(state, source)
                .unwrap_or(0)
                .min(u32::from(u8::MAX)) as u16,
        ),
        Stage::Draw(maximum) => (Kind::PayAndDraw, maximum),
    };
    let every_value = std::iter::once(0..u32::from(maximum) + 1);
    Some((kind, PayableCastX::from_runs(every_value)?))
}

#[cfg(test)]
thread_local! {
    /// How many X values the menus have checked, each with its own quote.
    static CHECKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Counts one checked X value for the tests.
pub(super) fn note_check() {
    #[cfg(test)]
    CHECKED.set(CHECKED.get() + 1);
}

pub(crate) fn draw_amounts(maximum: u16) -> impl Iterator<Item = u16> {
    let (_, options) =
        staged_x_options_v1(Stage::Draw(maximum)).expect("draw domain includes zero");
    options.values()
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

/// The menus with a nearly full pool, where a larger X can be payable
/// although a smaller one is not.
#[cfg(all(test, feature = "eternal-fixtures"))]
mod full_pool_tests {
    use super::*;
    use crate::mana::Pip;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::rl::{ActionSemanticV1, PlayerSeatV1};
    use ManaColor::{G, U};

    fn enchant(state: &mut GameState, land: ObjectId, name: &str) {
        let controller = state.objects.get(land).controller;
        let aura = put(state, controller, name, Zone::Battlefield);
        let link = &mut state.objects.get_mut(aura).v4;
        link.attached_to = Some(ObjectLinkV4 {
            object: land,
            zone_change_count: 0,
        });
        link.chosen_color = (name == "Utopia Sprawl").then_some(G);
        state.objects.get_mut(land).attachments.push(aura);
    }

    /// The values that `menu` offers, and how many it had to check.
    fn offered(menu: impl FnOnce() -> Option<(Kind, PayableCastX)>) -> (Vec<u16>, u32) {
        CHECKED.set(0);
        let values = menu()
            .map(|(_, options)| options.values().collect())
            .unwrap_or_default();
        (values, CHECKED.get())
    }

    /// `player` chooses how often to replicate a Stream of Thought, with
    /// `green` floating. In payment order, tapping an Island adds two green,
    /// the next Island one, the last Island none, and Academy three.
    fn replicating_stream(player: PlayerId, green: u8) -> (GameState, ObjectId) {
        let mut state = ready_state_for(player);
        let opponent = player.opponent();
        put(
            &mut state,
            opponent,
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        for (name, aura, count) in [
            ("Island", "Utopia Sprawl", 2),
            ("Island", "Wild Growth", 1),
            ("Island", "Wild Growth", 0),
            ("Tolarian Academy", "Wild Growth", 3),
        ] {
            let land = put(&mut state, player, name, Zone::Battlefield);
            for _ in 0..count {
                enchant(&mut state, land, aura);
            }
        }
        for _ in 0..3 {
            put(&mut state, player, "Myr Enforcer", Zone::Battlefield);
        }
        let stream = put(&mut state, player, "Stream of Thought", Zone::Hand);
        state.players[player.index()].mana_pool[G.pool_index()] = green;
        issue_and_step_for_test(&mut state, Action::CastSpell(stream)).unwrap();
        issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(opponent)))
            .unwrap();
        (state, stream)
    }

    #[test]
    fn issue1413_replicate_menu_holds_only_the_counts_that_can_be_paid() {
        for player in [PlayerId::P0, PlayerId::P1] {
            // With 100 green there is room for every trigger, and the menu
            // checks from the top down to the first count that can be paid.
            for (green, counts, checks) in [(255, &[0, 2][..], 256), (100, &[0, 1, 2][..], 254)] {
                let (mut state, stream) = replicating_stream(player, green);
                let option_count = u16::try_from(counts.len()).unwrap();
                assert_eq!(
                    advance_until_decision(&mut state),
                    Decision::ChooseEffectOption {
                        player,
                        source: stream,
                        option_count,
                    }
                );
                let pending = state.engine.pending_cast.clone().unwrap();
                let def = &card_def::CARD_DEFS[usize::from(pending.source_contract.card_def)];
                assert_eq!(
                    offered(|| staged_x_options_v1(Stage::Cast(&state, def, &pending))),
                    (counts.to_vec(), checks)
                );
                // The label and the record of the cast name the same counts.
                let actions = (0..option_count)
                    .map(|option_index| ActionSemanticV1::ChooseEffectOption {
                        actor: PlayerSeatV1::from(player),
                        source: crate::rl::card_ref(&state, stream).unwrap(),
                        option_index,
                        option_count,
                    })
                    .collect::<Vec<_>>();
                let (kind, shown) = display(&state, &actions).unwrap();
                assert!(kind == Kind::Replicate);
                assert_eq!(shown, counts);
                assert_eq!(
                    staged_cast_x_options_v1(def, &pending, &state).unwrap(),
                    Some(counts.to_vec())
                );
                // A count that is not on the menu is refused, however it
                // got into the pending cast.
                for count in 0..=3 {
                    let mut chosen = pending.clone();
                    chosen.set_selected_x_v59(count);
                    assert_eq!(
                        validate_pending_cast(&state, &chosen).is_ok(),
                        counts.contains(&count),
                        "{count} with {green} green"
                    );
                }
            }
        }
    }

    /// No card in this catalog has an activated ability with a mana X menu,
    /// so this checks the menu alone, with an ability that costs {X}{U}.
    #[test]
    fn issue1413_activation_x_menu_holds_only_the_values_that_can_be_paid() {
        const COST: &[CostComponent] = &[CostComponent::Mana(Cost {
            pips: &[Pip::Colored(U)],
            generic: 0,
            x_count: 1,
        })];
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(player);
            let source = put(&mut state, player, "Myr Enforcer", Zone::Battlefield);
            let island = put(&mut state, player, "Island", Zone::Battlefield);
            enchant(&mut state, island, "Wild Growth");
            let ability = ActivatedAbilityDef {
                cost: COST,
                target_spec: TargetSpec::None,
                effect: crate::eternal_cube_c9b_v1::figure_of_fable_tier_1,
                activation_zone: Zone::Battlefield,
                sorcery_speed_only: false,
                activation_target_filter: ActivationTargetFilter::TargetSpecOnly,
                max_activations_per_turn: None,
                face: None,
            };
            let pending = PendingActivation {
                source,
                source_zone_change_count: 0,
                controller: player,
                ability_index: 0,
                target_spec: TargetSpec::None,
                targets_chosen: vec![],
                target_contracts: vec![],
                cost_discard_paid: Some(vec![]),
                object_cost_chosen: vec![],
                crew_finished: false,
                loyalty_x: None,
                mana_x_v1: None,
                chandra_damage_v74: None,
                cauldron_grant: Default::default(),
                full_text_activation_v1: Default::default(),
            };
            // With 255 green, only generic mana makes room for the trigger.
            for (green, values, checks) in [(255, 1..=255, 256), (3, 0..=3, 253)] {
                state.players[player.index()].mana_pool[G.pool_index()] = green;
                assert_eq!(
                    offered(|| staged_x_options_v1(Stage::Mana(&state, &pending, &ability))),
                    (values.collect::<Vec<_>>(), checks)
                );
            }
        }
    }
}
