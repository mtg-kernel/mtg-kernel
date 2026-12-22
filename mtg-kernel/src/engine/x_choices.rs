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

/// Menus and quotes with a nearly full pool, where a larger X can be payable
/// although a smaller one is not.
#[cfg(all(test, feature = "eternal-fixtures"))]
mod full_pool_tests {
    use super::*;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::rl::{ActionSemanticV1, PlayerSeatV1};
    use ManaColor::{G, U};

    /// A Utopia Sprawl adds `color`, a Wild Growth always adds green.
    fn enchant(state: &mut GameState, land: ObjectId, name: &str, color: ManaColor) {
        let controller = state.objects.get(land).controller;
        let aura = put(state, controller, name, Zone::Battlefield);
        let link = &mut state.objects.get_mut(aura).v4;
        link.attached_to = Some(ObjectLinkV4 {
            object: land,
            zone_change_count: 0,
        });
        link.chosen_color = (name == "Utopia Sprawl").then_some(color);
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

    /// The labels that a player sees on the menu of `source`.
    fn shown(state: &GameState, player: PlayerId, source: ObjectId, count: u16) -> Vec<u16> {
        let actions = (0..count)
            .map(|option_index| ActionSemanticV1::ChooseEffectOption {
                actor: PlayerSeatV1::from(player),
                source: crate::rl::card_ref(state, source).unwrap(),
                option_index,
                option_count: count,
            })
            .collect::<Vec<_>>();
        let (kind, labels) = display(state, &actions).unwrap();
        assert!(kind == Kind::Replicate);
        labels
    }

    fn reloaded(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    /// `state` with `amount` already chosen for its pending cast.
    fn choosing(state: &GameState, amount: u16) -> GameState {
        let mut chosen = state.clone();
        let pending = chosen.engine.pending_cast.as_mut().unwrap();
        pending.set_selected_x_v59(amount);
        chosen
    }

    /// `player` chooses how often to replicate a Stream of Thought, with some
    /// mana of one color floating. Each of the `lands` has some copies of an
    /// Aura, and Academy makes a blue for each of the `artifacts`.
    fn replicating_stream(
        player: PlayerId,
        (color, floating): (ManaColor, u8),
        artifacts: usize,
        lands: &[(&str, &str, usize)],
    ) -> (GameState, ObjectId) {
        let mut state = ready_state_for(player);
        let opponent = player.opponent();
        put(
            &mut state,
            opponent,
            "Yavimaya, Cradle of Growth",
            Zone::Battlefield,
        );
        for &(name, aura, count) in lands {
            let land = put(&mut state, player, name, Zone::Battlefield);
            for _ in 0..count {
                enchant(&mut state, land, aura, color);
            }
        }
        for _ in 0..artifacts {
            put(&mut state, player, "Myr Enforcer", Zone::Battlefield);
        }
        let stream = put(&mut state, player, "Stream of Thought", Zone::Hand);
        state.players[player.index()].mana_pool[color.pool_index()] = floating;
        issue_and_step_for_test(&mut state, Action::CastSpell(stream)).unwrap();
        issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(opponent)))
            .unwrap();
        (state, stream)
    }

    #[test]
    fn issue1413_replicate_menu_holds_only_the_counts_that_can_be_paid() {
        let lands = [
            ("Island", "Utopia Sprawl", 2),
            ("Island", "Wild Growth", 1),
            ("Island", "Wild Growth", 0),
            ("Tolarian Academy", "Wild Growth", 3),
        ];
        for player in [PlayerId::P0, PlayerId::P1] {
            // The menu checks from the top down to the first count that the
            // usual search can pay. With 100 green there is room for every
            // trigger, and that is all. With 255 it goes down to zero, and
            // then checks each of the other counts by itself.
            for (green, counts, checks) in
                [(255, &[0, 2][..], 256 + 255), (100, &[0, 1, 2][..], 254)]
            {
                let (mut state, stream) = replicating_stream(player, (G, green), 3, &lands);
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
                assert_eq!(shown(&state, player, stream, option_count), counts);
                assert_eq!(
                    staged_cast_x_options_v1(def, &pending, &state).unwrap(),
                    Some(counts.to_vec())
                );
                // A count that is not on the menu is refused, however it
                // got into the pending cast.
                for count in 0..=3 {
                    let chosen = choosing(&state, count);
                    assert_eq!(
                        validate_pending_cast(
                            &chosen,
                            chosen.engine.pending_cast.as_ref().unwrap()
                        )
                        .is_ok(),
                        counts.contains(&count),
                        "{count} with {green} green"
                    );
                }
            }
        }
    }

    /// Nine replicates need Academy's blue and leave no room for its green.
    #[test]
    fn issue1413_replicate_menu_skips_nine_without_a_long_search() {
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut lands = vec![("Island", "Wild Growth", 0); 18];
            lands.push(("Tolarian Academy", "Wild Growth", 254));
            let (mut state, stream) = replicating_stream(player, (G, 20), 3, &lands);
            assert_eq!(
                advance_until_decision(&mut state),
                Decision::ChooseEffectOption {
                    player,
                    source: stream,
                    option_count: 10,
                }
            );
            let pending = state.engine.pending_cast.as_ref().unwrap();
            let def = &card_def::CARD_DEFS[usize::from(pending.source_contract.card_def)];
            let ((counts, checks), [usual, ..]) = crate::mana::count_work(|| {
                offered(|| staged_x_options_v1(Stage::Cast(&state, def, pending)))
            });
            assert_eq!(counts, [0, 1, 2, 3, 4, 5, 6, 7, 8, 10]);
            // Down to ten, and then each of the other counts.
            assert_eq!(checks, 246 + 255);
            assert!(usual < 1_000, "{usual}");
        }
    }

    /// Eight replicates leave too much blue for Academy's Sprawls, and the
    /// other lands are one mana short. To find that out, the search would try
    /// the ten floating blue and six of the nine Towers in every order. Only
    /// the seventh Tower that makes one blue instead of three mana shows it.
    /// The menu gives up before that. Then it offers eight if a higher count
    /// can be paid, as in any other menu, although eight can't.
    #[test]
    fn issue1413_replicate_menu_keeps_a_count_whose_search_is_too_long() {
        let mut lands = vec![("Tolarian Academy", "Utopia Sprawl", 0)];
        lands.extend([("Urza's Tower", "Abundant Growth", 1); 9]);
        lands.extend([("Urza's Mine", "Abundant Growth", 0); 3]);
        lands.push(("Urza's Power Plant", "Abundant Growth", 0));
        // From nine on, Academy has to pay. With 256 Sprawls it never can.
        for (player, sprawls, highest) in [
            (PlayerId::P0, 254, 17),
            (PlayerId::P1, 254, 17),
            (PlayerId::P0, 256, 7),
            (PlayerId::P1, 256, 7),
        ] {
            lands[0].2 = sprawls;
            let counts = (0..=highest).collect::<Vec<u16>>();
            let (mut live, stream) = replicating_stream(player, (U, 10), 26, &lands);
            let decision = Decision::ChooseEffectOption {
                player,
                source: stream,
                option_count: highest + 1,
            };
            assert_eq!(advance_until_decision(&mut live), decision);
            let mut loaded = reloaded(&live);
            assert_eq!(advance_until_decision(&mut loaded), decision);
            for state in [&live, &loaded] {
                let pending = state.engine.pending_cast.as_ref().unwrap();
                let def = &card_def::CARD_DEFS[usize::from(pending.source_contract.card_def)];
                let ((found, checks), [usual, payer_sets, symbol_steps]) =
                    crate::mana::count_work(|| {
                        offered(|| staged_x_options_v1(Stage::Cast(state, def, pending)))
                    });
                assert_eq!(found, counts);
                // Down to the highest, and then each of the other counts.
                assert_eq!(checks, 256 - u32::from(highest) + 255);
                assert!(usual >= 16_384, "{usual}");
                if highest > 8 {
                    // Eight stops at the limit, without a last try. If it is
                    // above the highest, the way down searches it to the end.
                    assert!(usual < 20_000, "{usual}");
                    assert_eq!((payer_sets, symbol_steps), (0, 0));
                }
                // A quote for eight alone searches to the end, as it always
                // did. After such a long search it makes no last try either.
                let chosen = choosing(state, 8);
                let pending = chosen.engine.pending_cast.as_ref().unwrap();
                let method =
                    finalized_cast_method(pending, pending.source_contract.cast_method, def);
                let (paid, [usual, payer_sets, symbol_steps]) = crate::mana::count_work(|| {
                    pending_cast_quote_v1(def, pending, method, false, 8, &chosen).is_some()
                });
                assert!(!paid);
                assert!(usual > 16_384, "{usual}");
                assert_eq!((payer_sets, symbol_steps), (0, 0));
                assert!(validate_pending_cast(&chosen, pending).is_err());
                // The counts around it, and the highest one, can be paid.
                for count in [7, 9, 17].into_iter().filter(|&count| count <= highest) {
                    let mut paid = state.clone();
                    issue_and_step_for_test(&mut paid, Action::ChooseEffectOption(count)).unwrap();
                    let pending = paid.engine.pending_cast.as_ref().unwrap();
                    assert_eq!(pending.selected_x_v59(), Some(count));
                    let next = advance_until_decision(&mut paid);
                    assert!(!matches!(next, Decision::Halted { .. }), "{next:?}");
                    assert!(paid.engine.pending_cast.is_none());
                    assert!(paid.stack.iter().any(|item| item.source == stream));
                }
            }
        }
    }

    /// With 253 green, only the second and third Island leave room for all the
    /// green, and only a last try finds them. It pays for Oracle. Twilight has
    /// an X, so the usual search has to pay for it without X. With 252 green
    /// the first two Islands do.
    #[test]
    fn issue1413_a_spell_with_an_amount_is_offered_without_a_last_try() {
        for player in [PlayerId::P0, PlayerId::P1] {
            for (green, usual) in [(252, true), (253, false)] {
                let mut live = ready_state_for(player);
                for growths in [2, 1, 1] {
                    let island = put(&mut live, player, "Island", Zone::Battlefield);
                    for _ in 0..growths {
                        enchant(&mut live, island, "Wild Growth", G);
                    }
                }
                let opponent = player.opponent();
                put(&mut live, opponent, "Dryad Arbor", Zone::Battlefield);
                let twilight = put(&mut live, player, "Blue Sun's Twilight", Zone::Hand);
                let oracle = put(&mut live, player, "Thassa's Oracle", Zone::Hand);
                live.players[player.index()].mana_pool[G.pool_index()] = green;
                for mut state in [live.clone(), reloaded(&live)] {
                    let Decision::CastSpellOrPass {
                        castable_spells, ..
                    } = advance_until_decision(&mut state)
                    else {
                        panic!("no priority")
                    };
                    let offered = |spell| castable_spells.contains(&spell);
                    assert_eq!(
                        (offered(twilight), offered(oracle)),
                        (usual, true),
                        "{green} green"
                    );
                }
            }
        }
    }

    /// Bolas's Citadel fixes X at zero before the player chooses a form.
    /// Bestow then pays mana through Future Sight and opens X again. With 253
    /// blue, only the last two Forests leave room for all the blue, and only a
    /// last try finds them, so Hydra is a creature without a question. With
    /// 252 the first two Forests can pay, and the player chooses the form.
    #[test]
    fn issue1413_bestow_that_opens_x_again_is_offered_without_a_last_try() {
        for player in [PlayerId::P0, PlayerId::P1] {
            for (blue, bestow) in [(252, true), (253, false)] {
                let mut start = ready_state_for(player);
                for name in ["Future Sight", "Bolas's Citadel", "Myr Enforcer"] {
                    put(&mut start, player, name, Zone::Battlefield);
                }
                for sprawls in [2, 1, 1] {
                    let forest = put(&mut start, player, "Forest", Zone::Battlefield);
                    for _ in 0..sprawls {
                        enchant(&mut start, forest, "Utopia Sprawl", U);
                    }
                }
                let hydra = put(&mut start, player, "Nyxborn Hydra", Zone::Library);
                start.players[player.index()].mana_pool[U.pool_index()] = blue;
                let life = start.players[player.index()].life;
                for mut state in [start.clone(), reloaded(&start)] {
                    let Decision::CastSpellOrPass {
                        castable_spells, ..
                    } = advance_until_decision(&mut state)
                    else {
                        panic!("no priority")
                    };
                    assert!(castable_spells.contains(&hydra));
                    issue_and_step_for_test(&mut state, Action::CastSpell(hydra)).unwrap();
                    let next = advance_until_decision(&mut state);
                    assert_eq!(advance_until_decision(&mut reloaded(&state)), next);
                    if bestow {
                        assert_eq!(
                            next,
                            Decision::ChooseSpellMode {
                                player,
                                spell: hydra,
                                mode_count: 2,
                                legal_modes: vec![0, 1],
                            }
                        );
                        let amount = |state: &GameState| {
                            let pending = state.engine.pending_cast.as_ref().unwrap();
                            pending.selected_x_v59()
                        };
                        assert_eq!(amount(&state), Some(0));
                        issue_and_step_for_test(&mut state, Action::ChooseSpellMode(1)).unwrap();
                        assert_eq!(amount(&state), None);
                    } else {
                        assert!(matches!(next, Decision::CastSpellOrPass { .. }), "{next:?}");
                        let item = state.stack.iter().find(|item| item.source == hydra);
                        let method = item.unwrap().v4.cast_method;
                        assert_eq!(method, Some(CastMethodV4::Normal));
                        assert_eq!(state.players[player.index()].life, life - 1);
                    }
                }
            }
        }
    }

    /// Two Spheres cost two more, and Gigadrowse can also be free. With 255
    /// Wild Growths on the Swamp, the usual search pays three Islands for the
    /// spell. For the free cast it taps the Swamp first, which leaves no room
    /// for an Island. Only a last try would find two Islands, so the player
    /// isn't asked. With 252 there is room for both, and the player chooses.
    #[test]
    fn issue1413_omniscience_offers_what_the_usual_search_can_pay() {
        for player in [PlayerId::P0, PlayerId::P1] {
            // For each choice, if there is one, how often the player can
            // replicate.
            for (growths, choices) in [
                (255, &[(None, 1)][..]),
                (252, &[(Some(0), 1), (Some(1), 2)][..]),
            ] {
                let mut start = ready_state_for(player);
                let opponent = player.opponent();
                let [sphere, _] = [(); 2].map(|()| {
                    put(
                        &mut start,
                        opponent,
                        "Sphere of Resistance",
                        Zone::Battlefield,
                    )
                });
                put(&mut start, player, "Omniscience", Zone::Battlefield);
                for (name, count) in [
                    ("Swamp", growths),
                    ("Island", 1),
                    ("Island", 1),
                    ("Island", 1),
                    ("Island", 1),
                ] {
                    let land = put(&mut start, player, name, Zone::Battlefield);
                    for _ in 0..count {
                        enchant(&mut start, land, "Wild Growth", G);
                    }
                }
                let spell = put(&mut start, player, "Gigadrowse", Zone::Hand);
                for action in [
                    Action::CastSpell(spell),
                    Action::ChooseTarget(Target::Object(sphere)),
                ] {
                    issue_and_step_for_test(&mut start, action).unwrap();
                }
                for &(choice, highest) in choices {
                    let mut live = start.clone();
                    if let Some(option) = choice {
                        let action = Action::ChooseEffectOption(option);
                        issue_and_step_for_test(&mut live, action).unwrap();
                    }
                    let decision = Decision::ChooseEffectOption {
                        player,
                        source: spell,
                        option_count: highest + 1,
                    };
                    assert_eq!(advance_until_decision(&mut live), decision);
                    let mut loaded = reloaded(&live);
                    assert_eq!(advance_until_decision(&mut loaded), decision);
                    for state in [&live, &loaded] {
                        let pending = state.engine.pending_cast.as_ref().unwrap();
                        let made = if choice == Some(1) {
                            HandFreeCastV1::WithoutManaCost
                        } else {
                            HandFreeCastV1::PayManaCost
                        };
                        assert_eq!(pending.hand_free_cast_v1, Some(made));
                        assert_eq!(pending.selected_x_v59(), None);
                        // The usual search alone offers the same counts.
                        let def =
                            &card_def::CARD_DEFS[usize::from(pending.source_contract.card_def)];
                        let method = CastMethodV4::Normal;
                        let usual = payable_cast_x_runs(0, 255, false, None, |x| {
                            crate::mana::without_last_resort(|| {
                                pending_cast_quote_v1(def, pending, method, false, x, state)
                                    .is_some()
                            })
                        });
                        let counts = (0..=highest).collect::<Vec<u16>>();
                        assert_eq!(usual.unwrap().values().collect::<Vec<_>>(), counts);
                        assert_eq!(shown(state, player, spell, highest + 1), counts);
                        for count in counts {
                            let mut paid = state.clone();
                            let action = Action::ChooseEffectOption(count);
                            issue_and_step_for_test(&mut paid, action).unwrap();
                            let next = advance_until_decision(&mut paid);
                            assert!(!matches!(next, Decision::Halted { .. }), "{next:?}");
                            assert!(paid.engine.pending_cast.is_none());
                            assert!(paid.stack.iter().any(|item| item.source == spell));
                        }
                    }
                }
            }
        }
    }

    /// Under Mycosynth Lattice, 247 floating colorless pay for most of the
    /// blue. The search first taps Academy for one black, thanks to Urborg.
    /// Then the other lands can pay for 252 replicates, but not for more. It
    /// has to see that before it has tried those lands in every order.
    #[test]
    fn issue1413_gigadrowse_can_be_replicated_253_and_254_times() {
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut live = ready_state_for(player);
            let academy = put(&mut live, player, "Tolarian Academy", Zone::Battlefield);
            // Gemstone Mine gets its counters as it enters.
            let mine = put(&mut live, player, "Gemstone Mine", Zone::Hand);
            issue_and_step_for_test(&mut live, Action::PlayLand(mine)).unwrap();
            let mut others = vec![mine];
            for name in ["Tropical Island", "Tundra", "Taiga"] {
                others.push(put(&mut live, player, name, Zone::Battlefield));
            }
            let urborg = "Urborg, Tomb of Yawgmoth";
            others.push(put(&mut live, player, urborg, Zone::Battlefield));
            for name in ["Mycosynth Lattice", "Zirda, the Dawnwaker"] {
                put(&mut live, player, name, Zone::Battlefield);
            }
            let monolith = put(&mut live, player, "Basalt Monolith", Zone::Battlefield);
            live.objects.get_mut(monolith).tapped = true;
            let spell = put(&mut live, player, "Gigadrowse", Zone::Hand);
            live.players[player.index()].mana_pool = [0, 0, 0, 0, 0, 247];
            issue_and_step_for_test(&mut live, Action::CastSpell(spell)).unwrap();
            let target = Action::ChooseTarget(Target::Object(monolith));
            issue_and_step_for_test(&mut live, target).unwrap();
            let decision = Decision::ChooseEffectOption {
                player,
                source: spell,
                option_count: 256,
            };
            assert_eq!(advance_until_decision(&mut live), decision);
            let mut loaded = reloaded(&live);
            assert_eq!(advance_until_decision(&mut loaded), decision);
            let counts = (0..=255).collect::<Vec<u16>>();
            for state in [&live, &loaded] {
                let pending = state.engine.pending_cast.as_ref().unwrap();
                let def = &card_def::CARD_DEFS[usize::from(pending.source_contract.card_def)];
                assert_eq!(
                    offered(|| staged_x_options_v1(Stage::Cast(state, def, pending))),
                    (counts.clone(), 1 + 255)
                );
                assert_eq!(shown(state, player, spell, 256), counts);
                let method =
                    finalized_cast_method(pending, pending.source_contract.cast_method, def);
                // 252 takes Academy's black and one mana from each other
                // land. The rest take Academy's nine blue and leave some.
                for (count, blue_left) in
                    [(252, None), (253, Some(2)), (254, Some(1)), (255, Some(0))]
                {
                    let (paid, [usual, payer_sets, symbol_steps]) = crate::mana::count_work(|| {
                        pending_cast_quote_v1(def, pending, method, false, count, state).is_some()
                    });
                    assert!(paid, "{count}");
                    assert!(usual < 2_000, "{usual} steps for {count}");
                    assert_eq!((payer_sets, symbol_steps), (0, 0));

                    // The player picks the count now, or picked it before the
                    // game was saved.
                    let mut picked = state.clone();
                    issue_and_step_for_test(&mut picked, Action::ChooseEffectOption(count))
                        .unwrap();
                    let saved = choosing(state, count);
                    for mut paid in [picked, reloaded(&saved)] {
                        let pending = paid.engine.pending_cast.clone().unwrap();
                        assert_eq!(pending.selected_x_v59(), Some(count));
                        assert_eq!(validate_pending_cast(&paid, &pending), Ok(()));
                        let next = advance_until_decision(&mut paid);
                        assert!(!matches!(next, Decision::Halted { .. }), "{next:?}");
                        assert!(paid.engine.pending_cast.is_none());
                        assert!(paid.stack.iter().any(|item| item.source == spell));
                        assert!(paid.objects.get(academy).tapped);
                        for &land in &others {
                            assert_eq!(paid.objects.get(land).tapped, blue_left.is_none());
                        }
                        assert_eq!(
                            paid.players[player.index()].mana_pool,
                            [0, blue_left.unwrap_or(0), 0, 0, 0, 0]
                        );
                    }
                }
            }
        }
    }

    /// Deprive returns a land, and any of the eight can be the one. All those
    /// choices together stay within the limits of a single quote.
    #[test]
    fn issue1413_deprive_shares_one_limit_over_all_lands_it_can_return() {
        for player in [PlayerId::P0, PlayerId::P1] {
            let opponent = player.opponent();
            let mut state = ready_state_for(opponent);
            let bolt = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
            let deprive = put(&mut state, player, "Deprive", Zone::Hand);
            // There is room for the triggers of any one land, but not of two.
            let mut lands = Vec::new();
            for growths in 8..=15 {
                let land = put(&mut state, player, "Island", Zone::Battlefield);
                for _ in 0..growths {
                    enchant(&mut state, land, "Wild Growth", G);
                }
                lands.push(land);
            }
            state.players[player.index()].mana_pool[G.pool_index()] = 240;
            state.players[opponent.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            for action in [
                Action::CastSpell(bolt),
                Action::ChooseTarget(Target::Player(player)),
                Action::Pass,
            ] {
                issue_and_step_for_test(&mut state, action).unwrap();
            }
            let def = &card_def::CARD_DEFS[usize::from(state.objects.get(deprive).card_def)];
            let quote = |returned: &[ObjectId]| {
                crate::mana::count_work(|| {
                    spell_costs_v1::selected_spell_offer_with_grant_v1(
                        def,
                        deprive,
                        Zone::Hand,
                        CastMethodV4::Normal,
                        false,
                        0,
                        0,
                        &[Target::Object(bolt)],
                        returned,
                        player,
                        &state,
                        &[],
                        None,
                        &crate::step_bound_v1::PreviewMeterV1::detached(),
                    )
                    .is_some()
                })
            };
            let (paid, [_, payer_sets, _]) = quote(&lands[..1]);
            assert!(!paid);
            assert!((17..128).contains(&payer_sets), "{payer_sets}");
            let (paid, [_, payer_sets, symbol_steps]) = quote(&[]);
            assert!(!paid);
            assert_eq!(payer_sets, 128);
            assert!(symbol_steps <= 16_384, "{symbol_steps}");
        }
    }
}
