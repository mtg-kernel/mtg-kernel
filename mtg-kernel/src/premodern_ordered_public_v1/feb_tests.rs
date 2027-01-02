use super::*;
use crate::{engine::Action, rl::ActionSemanticV1, surface::SurfaceAction};
use crate::{
    mana::ManaColor,
    state::{Step, Zone},
};

fn issued(
    owner: &FebSessionV1,
    viewer: PlayerSeatV1,
) -> (Box<FebNumericViewV1>, Option<FebDecisionV1>) {
    let FebCurrentV1::Decision { numeric, decision } = owner.current(viewer).unwrap() else {
        panic!(
            "FEB did not issue a decision: {:?}",
            owner.inner.current.as_ref().err()
        );
    };
    (numeric, decision)
}

fn assert_wire_matches_native(owner: &FebSessionV1, viewer: PlayerSeatV1) {
    let wire = crate::premodern_ordered_public_v1::feb_jsonl::fixture_wire_state(owner);
    let (numeric, token) = issued(owner, viewer);
    assert!(token.is_some());
    assert_eq!(wire["prompt"]["actor"], json!(viewer));
    assert_eq!(wire["prompt"]["prompt_seq"], numeric.step);
    let human = owner.human_current(viewer).unwrap().unwrap();
    assert_eq!(wire["human"], json!(human));
    assert_eq!(
        wire["numeric"]["actions"].as_array().unwrap().len(),
        human.actions.len()
    );
    for (wire, native) in wire["numeric"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .zip(numeric.actions)
    {
        assert_eq!(
            wire,
            &json!({"rows": native.rows(), "topology": native.topology()})
        );
    }
}

#[test]
fn frozen_feb_opening_step_and_same_owner_restore_match_native_both_seats() {
    let deck = resolve_frozen_mainboard_v1().unwrap();
    let rows = frozen_mainboard_rows_v1().unwrap();
    assert_eq!(rows.len(), 27);
    assert_eq!(rows[0].name, "Brushland");
    assert_eq!(rows.last().unwrap().name, "Survival of the Fittest");
    assert_eq!(
        deck.as_slice(),
        rows.iter()
            .flat_map(|row| {
                std::iter::repeat_n(card_id_by_name(&row.name).unwrap(), row.count as usize)
            })
            .collect::<Vec<_>>()
    );
    let volrath = card_id_by_name("Volrath's Shapeshifter").unwrap();
    assert_eq!(deck.iter().filter(|&&id| id == volrath).count(), 2);
    let resolved = crate::limited_session_v1::CustomDeckV1 {
        cards: rows.to_vec(),
        companion: None,
    }
    .resolve()
    .unwrap();
    assert_eq!(resolved, deck.as_slice());
    assert!(matches!(
        crate::card_def::preflight_fully_supported_deck(&resolved),
        Err(
            crate::card_def::DeckPreflightError::RequiresOrderedGraveyardOwnerV1 {
                card_def,
                name: "Volrath's Shapeshifter",
                ..
            }
        ) if card_def == volrath
    ));

    for first in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let first_player = native_seat(first);
        let other = first_player.opponent().into();
        let mut owner = FebSessionV1::reset(460_615, first).unwrap();
        let foreign = FebSessionV1::reset(460_615, first).unwrap();
        let mut native = owner.inner.clone();
        assert_eq!(owner.inner.game.starting_player, first_player);
        assert!(owner
            .inner
            .game
            .players
            .iter()
            .all(|p| p.hand.len() == 7 && p.library.len() == 53));
        let (initial, token) = issued(&owner, first);
        let token = token.unwrap();
        assert_eq!(initial.actor, first);
        assert_eq!(initial.actions.len(), 2);
        let (nonactor, authority) = issued(&owner, other);
        assert!(authority.is_none() && nonactor.actions.is_empty());

        let saved = owner.snapshot();
        let (_, foreign_token) = issued(&foreign, first);
        assert!(owner.step(&foreign_token.unwrap(), 0).is_err());
        assert!(owner.restore(&foreign.snapshot()).is_err());
        assert!(owner.step(&token, usize::MAX).is_err());
        assert_eq!(owner.inner.game.state_hash(), saved.inner.game.state_hash());

        let native_opening = native.surface.next_decision(&mut native.game);
        let menu = rl::legal_action_candidates_v1(&native_opening, &native.game).unwrap();
        let keep = menu
            .iter()
            .position(|row| {
                matches!(
                    row.record.semantic,
                    ActionSemanticV1::ChooseLondonMulligan {
                        mulligan: false,
                        ..
                    }
                )
            })
            .unwrap();
        assert_eq!(
            menu[keep].surface_action,
            SurfaceAction::Action(Action::ChooseLondonMulligan { mulligan: false })
        );
        owner.step(&token, keep).unwrap();
        native
            .surface
            .apply(&mut native.game, menu[keep].surface_action.clone())
            .unwrap();
        let next = native.surface.next_decision(&mut native.game);
        assert_eq!(
            rl::acting_player_for_surface_decision(&next, &native.game),
            Some(first_player.opponent())
        );
        assert_eq!(owner.inner.game.state_hash(), native.game.state_hash());

        owner.restore(&saved).unwrap();
        assert!(owner.step(&token, keep).is_err());
        let (restored, fresh) = issued(&owner, first);
        assert_eq!(restored.observation, initial.observation);
        assert_eq!(restored.actions, initial.actions);
        owner.step(&fresh.unwrap(), keep).unwrap();
        assert_eq!(owner.inner.game.state_hash(), native.game.state_hash());

        let mut played_land = false;
        for _ in 0..32 {
            let native_decision = native.surface.next_decision(&mut native.game);
            let chooser =
                rl::acting_player_for_surface_decision(&native_decision, &native.game).unwrap();
            let menu = rl::legal_action_candidates_v1(&native_decision, &native.game).unwrap();
            let land = menu
                .iter()
                .position(|row| matches!(row.record.semantic, ActionSemanticV1::PlayLand { .. }));
            let ordinal = land
                .or_else(|| {
                    menu.iter().position(|row| {
                        matches!(
                            row.record.semantic,
                            ActionSemanticV1::Pass { .. }
                                | ActionSemanticV1::ChooseLondonMulligan {
                                    mulligan: false,
                                    ..
                                }
                        )
                    })
                })
                .unwrap_or_else(|| panic!("unhandled native opening menu {native_decision:?}"));
            let (numeric, token) = issued(&owner, chooser.into());
            assert_eq!(numeric.actions.len(), menu.len());
            owner.step(&token.unwrap(), ordinal).unwrap();
            native
                .surface
                .apply(&mut native.game, menu[ordinal].surface_action.clone())
                .unwrap();
            let _ = native.surface.next_decision(&mut native.game);
            assert_eq!(owner.inner.game.state_hash(), native.game.state_hash());
            if land.is_some() {
                played_land = true;
                break;
            }
        }
        assert!(played_land);
    }
}

#[test]
fn frozen_feb_opening_packet_is_inert_to_opponent_hidden_copy_assignment() {
    let owner = FebSessionV1::reset(460_616, PlayerSeatV1::P0).unwrap();
    let mut paired = FebSessionV1::reset(460_616, PlayerSeatV1::P0).unwrap();
    let state = &mut paired.inner.game;
    let hand = state.players[1].hand[0];
    let library = state.players[1]
        .library
        .iter()
        .copied()
        .find(|&id| state.objects.get(id).card_def != state.objects.get(hand).card_def)
        .unwrap();
    let a = state.objects.get(hand).card_def;
    let b = state.objects.get(library).card_def;
    for (id, definition) in [(hand, b), (library, a)] {
        let object = state.objects.get_mut(id);
        object.card_def = definition;
        object.name = rl::card_name(definition);
        object.v4 = crate::state::ObjectStateV4::from_card_def(definition);
    }
    let (actual, _) = issued(&owner, PlayerSeatV1::P0);
    let (other, _) = issued(&paired, PlayerSeatV1::P0);
    assert_eq!(actual.observation, other.observation);
    assert_eq!(actual.actions, other.actions);
    assert_eq!(
        owner.human_current(PlayerSeatV1::P0).unwrap(),
        paired.human_current(PlayerSeatV1::P0).unwrap()
    );
    use crate::premodern_ordered_public_v1::feb_jsonl::fixture_wire_state;
    assert_eq!(fixture_wire_state(&owner), fixture_wire_state(&paired));
}

fn choose_label(owner: &mut FebSessionV1, viewer: PlayerSeatV1, starts_with: &str) {
    let human = owner.human_current(viewer).unwrap().unwrap();
    let ordinal = human
        .actions
        .iter()
        .find_map(|row| match row {
            FebHumanActionV1::Supported {
                native_ordinal,
                label,
            } if label.starts_with(starts_with) => Some(*native_ordinal),
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!(
                "missing Human action {starts_with:?} in {:?}",
                human.actions
            )
        });
    let (_, token) = issued(owner, viewer);
    owner.step_human(&token.unwrap(), ordinal).unwrap();
}

fn acting(owner: &FebSessionV1) -> PlayerSeatV1 {
    let Ok(BoundBoundaryV1::Decision(binding)) = &owner.inner.current else {
        panic!(
            "FEB fixture boundary absent: {:?}",
            owner.inner.current.as_ref().err()
        );
    };
    binding.actor.into()
}

fn stage_deck_card(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let id = card_id_by_name(name).unwrap();
    let objects = &state.players[player.index()];
    let object = objects
        .hand
        .iter()
        .chain(&objects.library)
        .copied()
        .find(|&object| state.objects.get(object).card_def == id)
        .unwrap();
    if state.objects.get(object).zone != zone {
        propose_and_commit(state, ProposedEvent::zone_change(object, zone));
    }
    object
}

fn main_phase_owner(seed: u64, seat: PlayerSeatV1) -> FebSessionV1 {
    let mut owner = FebSessionV1::reset(seed, seat).unwrap();
    choose_label(&mut owner, seat, "Keep this hand");
    choose_label(
        &mut owner,
        native_seat(seat).opponent().into(),
        "Keep this hand",
    );
    for _ in 0..16 {
        if owner.inner.game.step == Step::Main1 {
            break;
        }
        let viewer = acting(&owner);
        choose_label(&mut owner, viewer, "Pass priority");
    }
    assert_eq!(owner.inner.game.step, Step::Main1);
    owner
}

#[test]
fn frozen_feb_human_distinguishes_paid_krosan_reclamation_graveyard_targets() {
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let p = native_seat(seat);
        let opponent = p.opponent();
        let mut owner = main_phase_owner(460_618, seat);
        let state = &mut owner.inner.game;
        stage_deck_card(state, p, "Krosan Reclamation", Zone::Hand);
        let lower = stage_deck_card(state, opponent, "Wall of Roots", Zone::Graveyard);
        let middle = stage_deck_card(state, opponent, "Palinchron", Zone::Graveyard);
        let upper = stage_deck_card(state, opponent, "Wall of Roots", Zone::Graveyard);
        assert_eq!(
            state.players[opponent.index()].graveyard,
            [lower, middle, upper]
        );
        state.players[p.index()].mana_pool[ManaColor::G.pool_index()] = 1;
        state.players[p.index()].mana_pool[ManaColor::C.pool_index()] = 1;
        owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);
        choose_label(&mut owner, seat, "Begin casting Krosan Reclamation");
        choose_label(
            &mut owner,
            seat,
            "Choose your opponent for Krosan Reclamation",
        );

        let human = owner.human_current(seat).unwrap().unwrap();
        for (native_ordinal, position) in [(0, 1), (2, 3)] {
            assert_eq!(
                human.actions[native_ordinal],
                FebHumanActionV1::Supported {
                    native_ordinal,
                    label: format!(
                        "Choose Wall of Roots ({position} from bottom of your opponent's graveyard) for Krosan Reclamation"
                    ),
                }
            );
        }
        let (_, token) = issued(&owner, seat);
        owner.step_human(&token.unwrap(), 2).unwrap();
        choose_label(&mut owner, seat, "Finish selecting");
        for _ in 0..8 {
            if owner.inner.game.stack.is_empty() {
                break;
            }
            let viewer = acting(&owner);
            choose_label(&mut owner, viewer, "Pass priority");
        }
        let state = &owner.inner.game;
        assert_eq!(state.players[p.index()].mana_pool, [0; 6]);
        assert_eq!(state.players[opponent.index()].graveyard, [lower, middle]);
        assert_eq!(state.objects.get(upper).zone, Zone::Library);
    }
}

#[test]
fn frozen_feb_human_names_and_resolves_paid_cabal_therapy_both_seats() {
    use crate::effect::PendingEffectChoice;

    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let caster = native_seat(seat);
        let opponent = caster.opponent();
        let other_viewer = opponent.into();
        let mut owner = main_phase_owner(460_620, seat);
        let state = &mut owner.inner.game;
        let therapy = stage_deck_card(state, caster, "Cabal Therapy", Zone::Hand);
        let nonmatch = stage_deck_card(state, opponent, "Palinchron", Zone::Hand);
        let wall = card_id_by_name("Wall of Roots").unwrap();
        let target = &state.players[opponent.index()];
        let matching = target
            .hand
            .iter()
            .chain(&target.library)
            .copied()
            .filter(|&card| state.objects.get(card).card_def == wall)
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 3);
        for &card in &matching {
            if state.objects.get(card).zone != Zone::Hand {
                propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Hand));
            }
        }
        state.players[caster.index()].mana_pool[ManaColor::B.pool_index()] = 1;
        owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);
        choose_label(&mut owner, seat, "Begin casting Cabal Therapy");
        choose_label(&mut owner, seat, "Choose your opponent for Cabal Therapy");
        for _ in 0..8 {
            if owner.inner.game.engine.pending_effect.is_some() {
                break;
            }
            let viewer = acting(&owner);
            choose_label(&mut owner, viewer, "Pass priority");
        }
        let state = &owner.inner.game;
        assert_eq!(state.objects.get(therapy).zone, Zone::Stack);
        assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
        assert!(state.known_hand_cards(caster, opponent).is_empty());

        for expected in [
            "Choose names starting with W for Cabal Therapy",
            "Name Wall of Roots for Cabal Therapy",
        ] {
            assert_wire_matches_native(&owner, seat);
            let human = owner.human_current(seat).unwrap().unwrap();
            let (numeric, token) = issued(&owner, seat);
            let token = token.unwrap();
            assert_eq!(human.actions.len(), numeric.actions.len());
            assert!(human.actions.len() > 1);
            for (ordinal, row) in human.actions.iter().enumerate() {
                assert!(
                    matches!(row, FebHumanActionV1::Supported { native_ordinal, .. }
                    if *native_ordinal == ordinal)
                );
            }
            for rendered in [serde_json::to_string(&human).unwrap(), format!("{human:?}")] {
                assert!(!rendered.contains("arena_id"));
                assert!(!rendered.contains("zone_change_count"));
                assert!(!rendered.contains("TherapyV1"));
            }
            let other = owner.human_current(other_viewer).unwrap().unwrap();
            assert!(other.actions.is_empty());
            let (other, other_token) = issued(&owner, other_viewer);
            assert!(other.actions.is_empty() && other_token.is_none());

            let snapshot = owner.snapshot();
            let Some(PendingEffectChoice::ChooseOption { options, .. }) = owner
                .inner
                .game
                .engine
                .pending_effect
                .as_mut()
                .and_then(|pending| pending.choice.as_mut())
            else {
                panic!("Cabal Therapy did not reach a native naming stage");
            };
            options.swap(0, 1);
            let reordered = owner.human_current(seat).unwrap().unwrap();
            assert_eq!(reordered.actions.len(), human.actions.len());
            assert!(reordered.actions.iter().all(|row| matches!(
                row,
                FebHumanActionV1::Unsupported { action_kind, .. }
                    if action_kind == "choose_effect_option"
            )));
            assert!(owner.step_human(&token, 0).is_err());

            owner.restore(&snapshot).unwrap();
            assert!(owner.step_human(&token, 0).is_err());
            assert_eq!(owner.human_current(seat).unwrap().unwrap(), human);
            assert_eq!(issued(&owner, seat).0.actions, numeric.actions);
            choose_label(&mut owner, seat, expected);
        }

        // Round 23 (audit finding 1): with the interval crossed, the public
        // boundary refuses before any replay or projection of the pending
        // order (every public observation and a repeat answer start here).
        {
            let mut crossed = owner.inner.game.clone();
            let mut budget = crossed.engine.event_history.step_budget_v1();
            budget.steps = crate::step_bound_v1::STEP_BOUND_V1 + 1;
            crossed.engine.event_history.set_step_budget_v1(budget);
            assert_eq!(
                crate::graveyard_order_v1::public_boundary(&crossed, opponent)
                    .err()
                    .as_deref(),
                Some(crate::step_bound_v1::INTERVAL_CROSSED_V1)
            );
        }
        let order = crate::graveyard_order_v1::public_boundary(&owner.inner.game, opponent)
            .unwrap()
            .unwrap()
            .choice
            .unwrap();
        assert_eq!(order.native_candidates.len(), matching.len());
        let expected_order =
            [1, 2, 0].map(|index| ObjectId(order.native_candidates[index].arena_id));
        // Choose the second available card twice, leaving the first card forced last.
        for _ in 0..2 {
            assert_eq!(acting(&owner), other_viewer);
            let (_, token) = issued(&owner, other_viewer);
            owner.step_human(&token.unwrap(), 1).unwrap();
        }
        let state = &owner.inner.game;
        assert!(state.stack.is_empty());
        assert_eq!(state.objects.get(therapy).zone, Zone::Graveyard);
        let target = &state.players[opponent.index()];
        assert_eq!(target.graveyard, expected_order);
        for card in matching {
            assert!(state.engine.event_history.iter().any(|event| matches!(
                event,
                crate::event::CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Hand,
                    to: Zone::Graveyard,
                    ..
                } if *object == card
            )));
        }
        assert!(target.hand.contains(&nonmatch));
        assert!(state
            .known_hand_cards(caster, opponent)
            .iter()
            .any(|card| card.object == nonmatch));
    }
}

#[test]
fn frozen_feb_human_cycles_paid_unearth_both_seats() {
    let label = "Unearth: Pay {2} and discard this card to draw a card (cycling)";
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let player = native_seat(seat);
        let mut owner = main_phase_owner(460_621, seat);
        let state = &mut owner.inner.game;
        let unearth = stage_deck_card(state, player, "Unearth", Zone::Hand);
        let hand_count = state.players[player.index()].hand.len();
        let library_count = state.players[player.index()].library.len();
        state.players[player.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);

        assert_wire_matches_native(&owner, seat);
        let human = owner.human_current(seat).unwrap().unwrap();
        let ordinal = human
            .actions
            .iter()
            .find_map(|row| match row {
                FebHumanActionV1::Supported {
                    native_ordinal,
                    label: meaning,
                } if meaning == label => Some(*native_ordinal),
                _ => None,
            })
            .expect("paid Unearth offers its printed cycling ability");
        let (other, token) = issued(&owner, player.opponent().into());
        assert!(other.actions.is_empty() && token.is_none());
        let snapshot = owner.snapshot();
        let (numeric, token) = issued(&owner, seat);
        let token = token.unwrap();
        propose_and_commit(
            &mut owner.inner.game,
            ProposedEvent::zone_change(unearth, Zone::Library),
        );
        assert!(owner.step_human(&token, ordinal).is_err());
        owner.restore(&snapshot).unwrap();
        assert!(owner.step_human(&token, ordinal).is_err());
        assert_eq!(owner.human_current(seat).unwrap().unwrap(), human);
        assert_eq!(issued(&owner, seat).0.actions, numeric.actions);
        choose_label(&mut owner, seat, label);

        for _ in 0..8 {
            if owner.inner.game.stack.is_empty() {
                break;
            }
            let viewer = acting(&owner);
            choose_label(&mut owner, viewer, "Pass priority");
        }
        let state = &owner.inner.game;
        let actor = &state.players[player.index()];
        assert!(state.stack.is_empty());
        assert_eq!(state.objects.get(unearth).zone, Zone::Graveyard);
        assert_eq!(actor.mana_pool, [0; 6]);
        assert_eq!(actor.hand.len(), hand_count);
        assert_eq!(actor.library.len(), library_count - 1);
    }
}

#[test]
fn frozen_feb_human_resolves_paid_and_declined_guide_echo_both_seats() {
    use crate::{effect::PendingEffectChoice, state::StackItemKind};

    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let player = native_seat(seat);
        for (donated, departed, returned) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, false),
            (false, true, true),
        ] {
            let mut owner = main_phase_owner(460_622, seat);
            let source_name = if donated {
                "Volrath's Shapeshifter"
            } else {
                "Karmic Guide"
            };
            let state = &mut owner.inner.game;
            let source = stage_deck_card(state, player, source_name, Zone::Hand);
            let wall = stage_deck_card(state, player, "Wall of Roots", Zone::Graveyard);
            let donor =
                donated.then(|| stage_deck_card(state, player, "Karmic Guide", Zone::Graveyard));
            let mana = &mut state.players[player.index()].mana_pool;
            if donated {
                mana[ManaColor::U.pool_index()] = 2;
                mana[ManaColor::C.pool_index()] = 1;
            } else {
                mana[ManaColor::W.pool_index()] = 2;
                mana[ManaColor::C.pool_index()] = 3;
            }
            owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);
            choose_label(&mut owner, seat, &format!("Begin casting {source_name}"));

            let echo_published = |state: &GameState| {
                state.step == Step::Upkeep
                    && state.active_player == player
                    && state.stack.last().is_some_and(|item| {
                        item.kind == StackItemKind::TriggeredAbility && item.source == source
                    })
            };
            for _ in 0..96 {
                if echo_published(&owner.inner.game) {
                    break;
                }
                let viewer = acting(&owner);
                let human = owner.human_current(viewer).unwrap().unwrap();
                let ordinal = human
                    .actions
                    .iter()
                    .find_map(|row| match row {
                        FebHumanActionV1::Supported {
                            native_ordinal,
                            label,
                        } if [
                            "Choose Wall of Roots",
                            "Pass priority",
                            "Attack with none",
                            "Discard ",
                        ]
                        .iter()
                        .any(|prefix| label.starts_with(prefix)) =>
                        {
                            Some(*native_ordinal)
                        }
                        _ => None,
                    })
                    .expect("native FEB cast, entry, or turn progression");
                let (_, token) = issued(&owner, viewer);
                owner.step_human(&token.unwrap(), ordinal).unwrap();
            }
            let state = &mut owner.inner.game;
            assert!(echo_published(state));
            assert_eq!(state.objects.get(wall).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(source).zone, Zone::Battlefield);
            assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
            match (donor, departed) {
                (Some(donor), true) => {
                    let palinchron = stage_deck_card(state, player, "Palinchron", Zone::Hand);
                    let mana = &mut state.players[player.index()].mana_pool;
                    mana[ManaColor::C.pool_index()] = 4;
                    mana[ManaColor::U.pool_index()] = 2;
                    owner.inner.current =
                        bind_next(state, &mut owner.inner.surface, owner.inner.step);
                    choose_label(
                        &mut owner,
                        seat,
                        "Volrath's Shapeshifter: Pay {2} to discard",
                    );
                    for _ in 0..8 {
                        if owner.inner.game.engine.pending_discard.is_some() {
                            break;
                        }
                        let viewer = acting(&owner);
                        choose_label(&mut owner, viewer, "Pass priority");
                    }
                    choose_label(&mut owner, seat, "Discard Palinchron");
                    assert_eq!(
                        full_text_v1::active_text(&owner.inner.game, source)
                            .unwrap()
                            .donor()
                            .object,
                        palinchron
                    );
                    choose_label(
                        &mut owner,
                        seat,
                        "Volrath's Shapeshifter: Pay {2}{U}{U} to return this creature",
                    );
                    for _ in 0..8 {
                        if owner.inner.game.objects.get(source).zone == Zone::Hand {
                            break;
                        }
                        let viewer = acting(&owner);
                        choose_label(&mut owner, viewer, "Pass priority");
                    }
                    let state = &owner.inner.game;
                    assert_eq!(state.objects.get(source).zone, Zone::Hand);
                    assert_eq!(state.objects.get(donor).zone, Zone::Graveyard);
                    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
                    assert!(echo_published(state));
                }
                (Some(donor), false) => {
                    propose_and_commit(state, ProposedEvent::zone_change(donor, Zone::Exile));
                    assert!(full_text_v1::active_text(state, source).is_none());
                }
                (None, true) => {
                    propose_and_commit(state, ProposedEvent::zone_change(source, Zone::Hand));
                    if returned {
                        propose_and_commit(
                            state,
                            ProposedEvent::zone_change(source, Zone::Battlefield),
                        );
                    }
                }
                (None, false) => {}
            }
            let state = &mut owner.inner.game;
            let departed_zone = state.objects.get(source).zone;
            let departed_generation = state.objects.get(source).zone_change_count;
            let mana = &mut state.players[player.index()].mana_pool;
            mana[ManaColor::W.pool_index()] = 2;
            mana[ManaColor::C.pool_index()] = 3;
            let unpaid_pool = *mana;
            owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);
            for _ in 0..8 {
                if owner.inner.game.engine.pending_effect.is_some() {
                    break;
                }
                let viewer = acting(&owner);
                choose_label(&mut owner, viewer, "Pass priority");
            }

            let human = owner.human_current(seat).unwrap().unwrap();
            let (pay_label, decline_label) = if departed {
                (
                    format!("Pay {{3}}{{W}}{{W}} for Karmic Guide echo from {source_name} (original source left)"),
                    format!("Decline Karmic Guide echo from {source_name} (original source left)"),
                )
            } else {
                (
                    format!("Pay {{3}}{{W}}{{W}} to keep {source_name} (Karmic Guide echo, sacrifice if unpaid)"),
                    format!("Sacrifice {source_name} (Karmic Guide echo)"),
                )
            };
            assert_eq!(
                human.actions,
                [
                    FebHumanActionV1::Supported {
                        native_ordinal: 0,
                        label: pay_label,
                    },
                    FebHumanActionV1::Supported {
                        native_ordinal: 1,
                        label: decline_label,
                    },
                ]
            );
            assert_wire_matches_native(&owner, seat);
            assert!(owner
                .human_current(player.opponent().into())
                .unwrap()
                .unwrap()
                .actions
                .is_empty());
            if departed {
                let Ok(BoundBoundaryV1::Decision(binding)) = &owner.inner.current else {
                    panic!("departed echo must remain a native decision");
                };
                let (view, _) = owner.decision_view(binding, player).unwrap();
                let projection = &view.observation.stable.as_ref().unwrap().projection;
                let historical = &projection.stack.last().unwrap().source;
                assert_eq!(historical.zone, Zone::Battlefield);
                assert_ne!(
                    historical.zone_change_count,
                    owner.inner.game.objects.get(source).zone_change_count
                );
                let Some(NumericMenuV1::Native { actions }) = view.menu else {
                    panic!("departed echo must have numeric native actions");
                };
                assert_eq!(actions.len(), 2);
                assert!(actions.iter().all(|row| matches!(
                    &row.action.semantic,
                    ActionSemanticV1::ChooseEffectOption { source, .. } if source == historical
                )));
            }
            let (numeric, stale) = issued(&owner, seat);
            let stale = stale.unwrap();
            let snapshot = owner.snapshot();
            let Some(PendingEffectChoice::ChooseOption { options, .. }) = owner
                .inner
                .game
                .engine
                .pending_effect
                .as_mut()
                .and_then(|pending| pending.choice.as_mut())
            else {
                panic!("Karmic Guide echo must offer native effect options");
            };
            options.swap(0, 1);
            let reordered = owner.human_current(seat).unwrap().unwrap();
            assert_eq!(reordered.actions.len(), 2);
            assert!(reordered.actions.iter().all(|row| matches!(row,
                FebHumanActionV1::Unsupported { action_kind, .. } if action_kind == "choose_effect_option")));
            assert!(owner.step_human(&stale, 0).is_err());

            if departed && !returned {
                owner.restore(&snapshot).unwrap();
                let (_, token) = issued(&owner, seat);
                let state = &mut owner.inner.game;
                let pending = state.engine.pending_effect.as_mut().unwrap();
                let mut forged = pending.resolving_item.v4.ability_source_contract.unwrap();
                forged.zone = Zone::Hand;
                forged.zone_change_count = state.objects.get(source).zone_change_count;
                pending.resolving_item.v4.ability_source_contract = Some(forged);
                pending.ctx.ability_source_contract = Some(forged);
                state.stack.last_mut().unwrap().v4.ability_source_contract = Some(forged);
                assert!(owner.step_human(&token.unwrap(), 0).is_err());
            }

            for (ordinal, zone, mana) in [
                (
                    0,
                    if departed {
                        departed_zone
                    } else {
                        Zone::Battlefield
                    },
                    [0; 6],
                ),
                (
                    1,
                    if departed {
                        departed_zone
                    } else {
                        Zone::Graveyard
                    },
                    unpaid_pool,
                ),
            ] {
                owner.restore(&snapshot).unwrap();
                assert!(owner.step_human(&stale, ordinal).is_err());
                assert_eq!(owner.human_current(seat).unwrap().unwrap(), human);
                let (restored, token) = issued(&owner, seat);
                assert_eq!(restored.actions, numeric.actions);
                owner.step_human(&token.unwrap(), ordinal).unwrap();
                let state = &owner.inner.game;
                assert!(state.stack.is_empty());
                assert_eq!(state.objects.get(source).zone, zone);
                assert_eq!(state.players[player.index()].mana_pool, mana);
                if departed {
                    assert_eq!(
                        state.objects.get(source).zone_change_count,
                        departed_generation
                    );
                    assert!(!state.engine.event_history.iter().any(|event| matches!(
                        event,
                        crate::event::CommittedEvent::Sacrificed { object, .. } if *object == source
                    )));
                }
            }
        }
    }
}

/// A game whose next resolution is the echo of Karmic Guide, or of a Volrath's
/// Shapeshifter with its text, and whose player has Brushland and the other
/// mana, `white` of it {W}. Two {W} are the cost; Brushland can add one.
fn guide_echo_on_the_stack(
    seat: PlayerSeatV1,
    donated: bool,
    white: u8,
) -> (FebSessionV1, &'static str, ObjectId, ObjectId) {
    let player = native_seat(seat);
    let name = if donated {
        "Volrath's Shapeshifter"
    } else {
        "Karmic Guide"
    };
    let mut owner = main_phase_owner(460_623, seat);
    let state = &mut owner.inner.game;
    let source = stage_deck_card(state, player, name, Zone::Hand);
    stage_deck_card(state, player, "Wall of Roots", Zone::Graveyard);
    if donated {
        stage_deck_card(state, player, "Karmic Guide", Zone::Graveyard);
    }
    let brushland = stage_deck_card(state, player, "Brushland", Zone::Battlefield);
    let mana = &mut state.players[player.index()].mana_pool;
    if donated {
        mana[ManaColor::U.pool_index()] = 2;
        mana[ManaColor::C.pool_index()] = 1;
    } else {
        mana[ManaColor::W.pool_index()] = 2;
        mana[ManaColor::C.pool_index()] = 3;
    }
    owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);
    choose_label(&mut owner, seat, &format!("Begin casting {name}"));
    let echo_published = |state: &GameState| {
        state.step == Step::Upkeep
            && state.active_player == player
            && state.stack.last().is_some_and(|item| item.source == source)
    };
    for _ in 0..96 {
        if echo_published(&owner.inner.game) {
            break;
        }
        let viewer = acting(&owner);
        let human = owner.human_current(viewer).unwrap().unwrap();
        let progress = [
            "Choose Wall of Roots",
            "Pass priority",
            "Attack with none",
            "Discard ",
        ];
        let label = human
            .actions
            .iter()
            .find_map(|row| match row {
                FebHumanActionV1::Supported { label, .. }
                    if progress.iter().any(|prefix| label.starts_with(prefix)) =>
                {
                    Some(label.clone())
                }
                _ => None,
            })
            .expect("native FEB cast, entry, or turn progression");
        choose_label(&mut owner, viewer, &label);
    }
    let state = &mut owner.inner.game;
    assert!(echo_published(state));
    assert!(!state.objects.get(brushland).tapped);
    let mana = &mut state.players[player.index()].mana_pool;
    mana[ManaColor::W.pool_index()] = white;
    mana[ManaColor::C.pool_index()] = 3;
    owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);
    (owner, name, source, brushland)
}

fn resolve_guide_echo(owner: &mut FebSessionV1) {
    for _ in 0..8 {
        if owner.inner.game.engine.pending_effect.is_some() {
            return;
        }
        let viewer = acting(owner);
        choose_label(owner, viewer, "Pass priority");
    }
    panic!("the echo trigger did not resolve");
}

/// The three answers about the echo of `name`: pay, tap, sacrifice.
fn guide_echo_labels(name: &str) -> [String; 3] {
    [
        format!("Pay {{3}}{{W}}{{W}} to keep {name} (Karmic Guide echo, sacrifice if unpaid)"),
        "Tap Brushland for {W} and take its damage (Karmic Guide echo)".to_owned(),
        format!("Sacrifice {name} (Karmic Guide echo)"),
    ]
}

/// The deck plays Karmic Guide and Brushland together (#1793). With one {W}
/// the tap is asked for at once, with two the payment.
#[test]
fn frozen_feb_human_names_the_damaging_tap_that_pays_guide_echo_both_seats() {
    for (seat, donated) in [
        (PlayerSeatV1::P0, false),
        (PlayerSeatV1::P1, false),
        (PlayerSeatV1::P0, true),
        (PlayerSeatV1::P1, true),
    ] {
        let player = native_seat(seat);
        let assert_labels = |owner: &FebSessionV1, expected: [&String; 2]| {
            let human = owner.human_current(seat).unwrap().unwrap();
            let expected = expected.iter().enumerate().map(|(native_ordinal, label)| {
                FebHumanActionV1::Supported {
                    native_ordinal,
                    label: (*label).clone(),
                }
            });
            assert_eq!(human.actions, expected.collect::<Vec<_>>());
            assert_wire_matches_native(owner, seat);
            let other = owner.human_current(player.opponent().into());
            assert!(other.unwrap().unwrap().actions.is_empty());
        };

        let (mut owner, name, source, brushland) = guide_echo_on_the_stack(seat, donated, 1);
        let life = owner.inner.game.players[player.index()].life;
        resolve_guide_echo(&mut owner);
        let [pay, tap, sacrifice] = guide_echo_labels(name);
        assert_labels(&owner, [&tap, &sacrifice]);
        assert_eq!(owner.inner.game.players[player.index()].life, life);
        assert!(!owner.inner.game.objects.get(brushland).tapped);
        let asked = owner.snapshot();
        choose_label(&mut owner, seat, &sacrifice);
        let state = &owner.inner.game;
        assert!(state.stack.is_empty());
        assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
        assert_eq!(state.players[player.index()].life, life);
        assert!(!state.objects.get(brushland).tapped);

        owner.restore(&asked).unwrap();
        choose_label(&mut owner, seat, &tap);
        assert_labels(&owner, [&pay, &sacrifice]);
        assert_eq!(owner.inner.game.players[player.index()].life, life - 1);
        assert!(owner.inner.game.objects.get(brushland).tapped);
        let snapshot = owner.snapshot();
        for (answer, zone, left) in [
            (&pay, Zone::Battlefield, [0, 0]),
            (&sacrifice, Zone::Graveyard, [2, 3]),
        ] {
            owner.restore(&snapshot).unwrap();
            assert_labels(&owner, [&pay, &sacrifice]);
            choose_label(&mut owner, seat, answer);
            let state = &owner.inner.game;
            assert!(state.stack.is_empty());
            assert_eq!(state.objects.get(source).zone, zone);
            let mana = state.players[player.index()].mana_pool;
            let pool = [ManaColor::W, ManaColor::C].map(|color| mana[color.pool_index()]);
            assert_eq!(pool, left);
            assert_eq!(state.players[player.index()].life, life - 1);
        }

        // Payable without damage: neither answer costs life.
        let (mut owner, name, source, brushland) = guide_echo_on_the_stack(seat, donated, 2);
        let life = owner.inner.game.players[player.index()].life;
        resolve_guide_echo(&mut owner);
        let [pay, _, sacrifice] = guide_echo_labels(name);
        assert_labels(&owner, [&pay, &sacrifice]);
        let snapshot = owner.snapshot();
        for (answer, zone) in [(&pay, Zone::Battlefield), (&sacrifice, Zone::Graveyard)] {
            owner.restore(&snapshot).unwrap();
            choose_label(&mut owner, seat, answer);
            let state = &owner.inner.game;
            assert_eq!(state.objects.get(source).zone, zone);
            assert_eq!(state.players[player.index()].life, life);
            assert!(!state.objects.get(brushland).tapped);
        }
    }
}

/// An older program asked "pay or sacrifice" where this one asks for the tap.
/// Here the payable question waits and one {W} is taken away behind it, for
/// the printed trigger and for a real donated one. This game's observation and
/// both exports name the reason too, for both viewers, also after a save and
/// load.
#[test]
fn a_waiting_old_guide_echo_question_is_refused_by_name_both_seats() {
    use crate::eternal_premodern_p2d_v1::ECHO_QUESTION_NEEDS_TAP_V1;
    use crate::infoset_v1::{export_v2, export_v3, ExportErrorV1, ExportInputV1, RefusalCodeV1};
    for (seat, donated) in [
        (PlayerSeatV1::P0, false),
        (PlayerSeatV1::P1, false),
        (PlayerSeatV1::P0, true),
        (PlayerSeatV1::P1, true),
    ] {
        let player = native_seat(seat);
        let (mut owner, _, source, brushland) = guide_echo_on_the_stack(seat, donated, 2);
        resolve_guide_echo(&mut owner);
        let mut state = owner.inner.game.clone();
        assert!(crate::effect::validate_pending_effect_choice(&state).is_ok());
        let white = ManaColor::W.pool_index();
        state.players[player.index()].mana_pool[white] = 1;

        let bytes = serde_json::to_vec(&state).unwrap();
        let refusal = crate::effect::validate_pending_effect_choice(&state).unwrap_err();
        assert_eq!(refusal, ECHO_QUESTION_NEEDS_TAP_V1);
        assert!(matches!(
            crate::engine::advance_until_decision(&mut state),
            crate::engine::Decision::Halted {
                mechanic: UnsupportedMechanic::EchoQuestionNeedsDamagingTapV1,
                source: halted,
            } if halted == source
        ));
        for option in [0, 1] {
            let refusal = crate::engine::step(&mut state, Action::ChooseEffectOption(option));
            assert_eq!(refusal.unwrap_err(), ECHO_QUESTION_NEEDS_TAP_V1);
            let refusal = crate::effect::choose_resumable_option(&mut state, option);
            assert_eq!(refusal.unwrap_err(), ECHO_QUESTION_NEEDS_TAP_V1);
        }
        let mut decks = [Vec::new(), Vec::new()];
        for (_, object) in state.objects.iter() {
            decks[object.owner.index()].push(object.card_def);
        }
        let loaded: GameState = serde_json::from_slice(&bytes).unwrap();
        for state in [&state, &loaded] {
            for viewer in [PlayerId::P0, PlayerId::P1] {
                let inner = &owner.inner;
                let seen =
                    rl::observe_premodern_ordered_v1(state, &inner.surface, viewer, inner.step);
                assert_eq!(seen.unwrap_err().to_string(), ECHO_QUESTION_NEEDS_TAP_V1);
                let input = ExportInputV1 {
                    state,
                    journal: state.observation_journal.notes(),
                    viewer,
                    decklists: [&decks[0], &decks[1]],
                    marks: None,
                };
                for export in [export_v2(&input), export_v3(&input)] {
                    assert_eq!(
                        export.unwrap_err(),
                        ExportErrorV1::Refused {
                            code: RefusalCodeV1::R3,
                            detail: ECHO_QUESTION_NEEDS_TAP_V1.into(),
                        }
                    );
                }
            }
            assert_eq!(serde_json::to_vec(state).unwrap(), bytes);
        }

        // Nothing can pay: the old question is still this program's own.
        state.objects.get_mut(brushland).tapped = true;
        assert!(crate::effect::validate_pending_effect_choice(&state).is_ok());
    }
}

/// On the wire, the damage needs an answer to the tap question itself. The
/// requests before it, sent again, bring no damage, and neither does
/// declining it or paying afterwards.
#[test]
fn a_v2_server_deals_guide_echo_damage_only_for_a_new_answer_both_seats() {
    use crate::premodern_ordered_public_v1::feb_jsonl::{fixture_server, FebJsonlServerV1};
    fn send(server: &mut FebJsonlServerV1, id: &str, mut body: Value) -> Value {
        body["request_id"] = json!(id);
        body["schema_version"] = json!(1);
        serde_json::from_str(&server.handle_line(&body.to_string())).unwrap()
    }
    fn answer(reply: &Value, label: &str) -> Value {
        let rows = reply["state"]["human"]["actions"].as_array().unwrap();
        let ordinal = rows.iter().position(|row| row["label"] == label);
        let ordinal = ordinal.unwrap_or_else(|| panic!("no {label:?} in {rows:?}"));
        json!({"request_type": "step", "prompt": reply["state"]["prompt"],
            "native_ordinal": ordinal, "submission": "human"})
    }
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        for donated in [false, true] {
            for decline in [false, true] {
                let (owner, name, _, _) = guide_echo_on_the_stack(seat, donated, 1);
                let [pay, tap, sacrifice] = guide_echo_labels(name);
                let mut server = fixture_server(owner);
                let life = |reply: &Value| {
                    reply["state"]["human"]["scene"]["life"][native_seat(seat).index()]
                        .as_i64()
                        .unwrap()
                };
                let mut reply = send(&mut server, "current", json!({"request_type": "current"}));
                assert_eq!(reply["profile"], "mtg-kernel-premodern-feb-ordered/v2");
                let before = life(&reply);
                let mut passed = Value::Null;
                for pass in ["pass-1", "pass-2"] {
                    passed = answer(&reply, "Pass priority");
                    reply = send(&mut server, pass, passed.clone());
                }
                let asked = reply.clone();
                let labels = asked["state"]["human"]["actions"].as_array().unwrap();
                let labels = labels.iter().map(|row| row["label"].clone());
                assert_eq!(labels.collect::<Vec<_>>(), [json!(tap), json!(sacrifice)]);
                assert_eq!(asked["state"]["prompt"]["actor"], json!(seat));
                assert_eq!(life(&asked), before);

                // The last request again, as it was and under a new id.
                assert_eq!(send(&mut server, "pass-2", passed.clone()), asked);
                let again = send(&mut server, "pass-again", passed);
                assert_eq!(again["state"], asked["state"]);

                let choice = answer(&asked, if decline { &sacrifice } else { &tap });
                let chosen = send(&mut server, "chosen", choice.clone());
                let after = before - i64::from(!decline);
                assert_eq!(life(&chosen), after);
                let again = send(&mut server, "chosen-again", choice);
                assert_eq!(again["state"], chosen["state"]);
                if !decline {
                    let paid = send(&mut server, "paid", answer(&chosen, &pay));
                    assert_eq!(life(&paid), after);
                }
            }
        }
    }
}

#[test]
fn frozen_feb_human_order_exposes_only_presentation_and_sealed_ordinals() {
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let p = native_seat(seat);
        let mut owner = main_phase_owner(460_619, seat);
        let state = &mut owner.inner.game;
        let first = stage_deck_card(state, p, "Palinchron", Zone::Hand);
        let second = stage_deck_card(state, p, "Triskelion", Zone::Hand);
        let third = stage_deck_card(state, p, "Wall of Roots", Zone::Hand);
        crate::event::propose_and_commit_batch(
            state,
            vec![
                ProposedEvent::zone_change(first, Zone::Graveyard),
                ProposedEvent::zone_change(second, Zone::Graveyard),
                ProposedEvent::zone_change(third, Zone::Graveyard),
            ],
        );
        owner.inner.current = bind_next(state, &mut owner.inner.surface, owner.inner.step);

        let actor_view = owner.human_current(seat).unwrap().unwrap();
        assert_wire_matches_native(&owner, seat);
        let order = actor_view.ordered.order_choice.as_ref().unwrap();
        assert_eq!(
            order.action_labels,
            [
                "Place Palinchron next (choice 1)",
                "Place Triskelion next (choice 2)",
                "Place Wall of Roots next (choice 3)",
            ]
        );
        for rendered in [
            serde_json::to_string(&actor_view).unwrap(),
            format!("{actor_view:?}"),
        ] {
            assert!(!rendered.contains("arena_id"));
            assert!(!rendered.contains("zone_change_count"));
        }
        let other = owner.human_current(p.opponent().into()).unwrap().unwrap();
        assert!(other.ordered.order_choice.is_none() && other.actions.is_empty());

        choose_label(&mut owner, seat, "Place Triskelion next");
        let next = owner.human_current(seat).unwrap().unwrap();
        assert_eq!(
            next.ordered
                .order_choice
                .as_ref()
                .unwrap()
                .chosen_bottom_first,
            ["Triskelion"]
        );
        choose_label(&mut owner, seat, "Place Wall of Roots next");
        assert_eq!(
            owner.inner.game.players[p.index()].graveyard,
            [second, third, first]
        );
    }
}

#[test]
fn frozen_feb_human_paid_volrath_discard_and_wall_mana_both_seats() {
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let p = native_seat(seat);
        for with_donor in [false, true] {
            let mut owner = main_phase_owner(460_617, seat);
            let source = stage_deck_card(
                &mut owner.inner.game,
                p,
                "Volrath's Shapeshifter",
                Zone::Hand,
            );
            let donor = with_donor.then(|| {
                stage_deck_card(&mut owner.inner.game, p, "Wall of Roots", Zone::Graveyard)
            });
            let mana = &mut owner.inner.game.players[p.index()].mana_pool;
            mana[ManaColor::U.pool_index()] = 2;
            mana[ManaColor::C.pool_index()] = if with_donor { 1 } else { 3 };
            owner.inner.current = bind_next(
                &mut owner.inner.game,
                &mut owner.inner.surface,
                owner.inner.step,
            );
            choose_label(&mut owner, seat, "Begin casting Volrath's Shapeshifter");
            for _ in 0..8 {
                if owner.inner.game.stack.is_empty() {
                    break;
                }
                let viewer = acting(&owner);
                choose_label(&mut owner, viewer, "Pass priority");
            }
            assert_eq!(owner.inner.game.objects.get(source).zone, Zone::Battlefield);
            let human = owner.human_current(seat).unwrap().unwrap();
            assert!(!serde_json::to_string(&human).unwrap().contains("arena_id"));
            assert!(owner
                .human_current(p.opponent().into())
                .unwrap()
                .unwrap()
                .actions
                .is_empty());
            let snapshot = owner.snapshot();
            let (_, stale) = issued(&owner, seat);
            owner.restore(&snapshot).unwrap();
            assert!(owner.step_human(&stale.unwrap(), 0).is_err());
            assert_eq!(owner.human_current(seat).unwrap().unwrap(), human);

            if let Some(donor) = donor {
                assert_eq!(
                    full_text_v1::active_text(&owner.inner.game, source)
                        .unwrap()
                        .donor()
                        .object,
                    donor
                );
                choose_label(
                    &mut owner,
                    seat,
                    "Put a -0/-1 counter on Volrath's Shapeshifter",
                );
                let state = &owner.inner.game;
                assert_eq!(
                    state.players[p.index()].mana_pool[ManaColor::G.pool_index()],
                    1
                );
                assert_eq!(state.objects.get(source).counters.minus0_minus1, 1);
                assert_eq!(state.objects.get(donor).counters.minus0_minus1, 0);
            } else {
                assert!(full_text_v1::active_text(&owner.inner.game, source).is_none());
                let before = owner.inner.game.players[p.index()].hand.len();
                choose_label(
                    &mut owner,
                    seat,
                    "Volrath's Shapeshifter: Pay {2} to discard a card",
                );
                for _ in 0..8 {
                    if owner.inner.game.engine.pending_discard.is_some() {
                        break;
                    }
                    let viewer = acting(&owner);
                    choose_label(&mut owner, viewer, "Pass priority");
                }
                choose_label(&mut owner, seat, "Discard ");
                assert_eq!(owner.inner.game.players[p.index()].hand.len(), before - 1);
                assert_eq!(owner.inner.game.players[p.index()].mana_pool, [0; 6]);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct FebReplayStep {
    step: u64,
    actor: PlayerSeatV1,
    menu_digest: [u8; 32],
    native_ordinal: usize,
}

fn feb_menu_digest(numeric: &FebNumericViewV1, human: &FebHumanViewV1) -> [u8; 32] {
    let numeric_menu: Vec<_> = numeric
        .actions
        .iter()
        .map(|tree| (tree.rows(), tree.topology()))
        .collect();
    let payload = serde_json::to_vec(&(&human.actions, numeric_menu)).unwrap();
    Sha256::digest(payload).into()
}

fn feb_action_rank(label: &str) -> u8 {
    if label == "Keep this hand"
        || label.starts_with("Play ")
        || (label.starts_with("Attack with ") && label != "Attack with none")
        || (label.starts_with("Block ") && !label.ends_with(" with none"))
    {
        0
    } else if label.starts_with("Begin casting ") {
        1
    } else if label == "Pass priority" {
        3
    } else if label == "Take a mulligan"
        || label.starts_with("Activate the mana ability")
        || label.contains(": ")
        || label.starts_with("Tap ")
        || label.starts_with("Put a -0/-1 counter")
    {
        4
    } else {
        2
    }
}

fn play_frozen_feb_mirror(
    starting: PlayerSeatV1,
    expected: Option<&[FebReplayStep]>,
) -> (FebSessionV1, Option<PlayerSeatV1>, Vec<FebReplayStep>) {
    const SEED: u64 = 20_261_108;
    // Match the Eternal catalog harness's physical-decision cap.
    const MAX_ACTIONS: u64 = 65_536;
    let mut owner = FebSessionV1::reset(SEED, starting).unwrap();
    let mut trace = Vec::new();
    let mut restored = false;
    for step in 0..=MAX_ACTIONS {
        let at = || format!("FEB seed {SEED} starting {starting:?} step {step}");
        let (numeric, decision) = match owner.current(PlayerSeatV1::P0) {
            Ok(FebCurrentV1::Decision { numeric, decision }) => (numeric, decision),
            Ok(FebCurrentV1::GameOver { winner }) => {
                assert!(matches!(
                    owner.current(PlayerSeatV1::P1),
                    Ok(FebCurrentV1::GameOver { winner: other }) if winner == other
                ));
                assert!(
                    restored || expected.is_some(),
                    "{} reached terminal without restoring a cast boundary",
                    at()
                );
                if let Some(expected) = expected {
                    assert_eq!(trace.len(), expected.len(), "{}", at());
                }
                return (owner, winner, trace);
            }
            Ok(FebCurrentV1::NativeHalt) => {
                panic!("{} native halt: {:?}", at(), owner.inner.game.engine.halted);
            }
            Ok(FebCurrentV1::RegisteredHaltV1 { mechanic, source }) => {
                panic!(
                    "{} unexpected registered halt {:?} source {:?}",
                    at(),
                    mechanic,
                    source
                );
            }
            Ok(FebCurrentV1::UnsupportedDecision) => {
                panic!(
                    "{} unsupported decision: {:?}",
                    at(),
                    owner.inner.current.as_ref().err()
                );
            }
            Err(error) => panic!("{} numeric view: {error}", at()),
        };
        assert!(step < MAX_ACTIONS, "{} exceeded action cap", at());
        let actor = numeric.actor;
        let (numeric, token) = if let Some(token) = decision {
            assert_eq!(actor, PlayerSeatV1::P0, "{}", at());
            (numeric, token)
        } else {
            assert_eq!(actor, PlayerSeatV1::P1, "{}", at());
            assert!(numeric.actions.is_empty(), "{}", at());
            let (actor_view, token) = issued(&owner, actor);
            (
                actor_view,
                token.expect("actor receives sealed FEB decision"),
            )
        };
        let human = owner
            .human_current(actor)
            .unwrap_or_else(|error| panic!("{} Human view: {error}", at()))
            .expect("actor has a FEB Human decision");
        assert_eq!((human.step, human.actor), (step, actor), "{}", at());
        assert_eq!((numeric.step, numeric.actor), (step, actor), "{}", at());
        assert_eq!(numeric.actions.len(), human.actions.len(), "{}", at());

        if step == 0 {
            assert_eq!(actor, starting, "{}", at());
        }
        let labels: Vec<_> = human
            .actions
            .iter()
            .enumerate()
            .map(|(ordinal, row)| {
                let FebHumanActionV1::Supported {
                    native_ordinal,
                    label,
                } = row
                else {
                    panic!("{} unsupported Human row: {row:?}", at());
                };
                assert_eq!(*native_ordinal, ordinal, "{}", at());
                label.as_str()
            })
            .collect();
        let recorded = expected.map(|steps| {
            steps
                .get(step as usize)
                .unwrap_or_else(|| panic!("{} replay continued past recorded terminal", at()))
        });
        let ordinal = if let Some(recorded) = recorded {
            recorded.native_ordinal
        } else {
            labels
                .iter()
                .enumerate()
                .min_by_key(|&(ordinal, label)| {
                    // Native attack subsets are ordered from smaller masks to
                    // larger masks. Prefer the last legal nonempty group so a
                    // first zero-power attacker cannot starve later attackers.
                    let tie = if label.starts_with("Attack with ") && *label != "Attack with none" {
                        usize::MAX - ordinal
                    } else {
                        ordinal
                    };
                    (feb_action_rank(label), tie)
                })
                .expect("FEB decision has a legal action")
                .0
        };
        let label = *labels
            .get(ordinal)
            .unwrap_or_else(|| panic!("{} recorded ordinal {ordinal} is outside the menu", at()));
        let receipt = FebReplayStep {
            step,
            actor,
            menu_digest: feb_menu_digest(&numeric, &human),
            native_ordinal: ordinal,
        };
        if let Some(recorded) = recorded {
            assert_eq!(&receipt, recorded, "{}", at());
        }
        let checkpoint = (recorded.is_none() && !restored && label.starts_with("Begin casting "))
            .then(|| owner.snapshot());
        let result = if recorded.is_some() {
            owner.step(&token, ordinal)
        } else {
            owner.step_human(&token, ordinal)
        };
        result.unwrap_or_else(|error| panic!("{} action {ordinal} {label:?}: {error}", at()));

        if let Some(checkpoint) = checkpoint {
            let next_hash = owner.inner.game.state_hash();
            let next_human = owner.human_current(PlayerSeatV1::P0).unwrap();
            owner.restore(&checkpoint).unwrap();
            assert!(owner.step(&token, ordinal).is_err());
            let (reset_view, fresh) = issued(&owner, actor);
            assert_eq!(reset_view.observation, numeric.observation, "{}", at());
            assert_eq!(reset_view.actions, numeric.actions, "{}", at());
            assert_eq!(owner.human_current(actor).unwrap().as_ref(), Some(&human));
            owner.step(&fresh.unwrap(), ordinal).unwrap();
            assert_eq!(owner.inner.game.state_hash(), next_hash, "{}", at());
            assert_eq!(owner.human_current(PlayerSeatV1::P0).unwrap(), next_human);
            restored = true;
        }
        trace.push(receipt);
    }
    unreachable!("FEB terminal or action cap checked on every iteration")
}

#[test]
fn frozen_feb_mirrors_reach_native_terminal_and_replay_both_starting_seats() {
    use crate::event::CommittedEvent;

    for starting in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let (actual, winner, trace) = play_frozen_feb_mirror(starting, None);
        let history = &actual.inner.game.engine.event_history;
        for player in [PlayerId::P0, PlayerId::P1] {
            assert!(
                history.iter().any(|event| matches!(
                    event,
                    CommittedEvent::SpellCast { controller, .. } if *controller == player
                )),
                "FEB starting {starting:?} had no native cast for {player:?}"
            );
        }
        assert!(
            history.iter().any(|event| matches!(
                event,
                CommittedEvent::CombatDamageToPlayer { amount, .. } if *amount > 0
            )),
            "FEB starting {starting:?} had no actual combat damage to a player"
        );

        let (replay, replay_winner, replay_trace) = play_frozen_feb_mirror(starting, Some(&trace));
        assert_eq!(winner, replay_winner, "FEB starting {starting:?}");
        assert_eq!(trace, replay_trace, "FEB starting {starting:?}");
        assert_eq!(
            actual.inner.game.state_hash(),
            replay.inner.game.state_hash()
        );
        assert!(
            history == &replay.inner.game.engine.event_history,
            "FEB starting {starting:?} replay changed native event receipts"
        );
    }
}

fn premodern_ids(rows: &[(&str, usize)]) -> Vec<u16> {
    rows.iter()
        .flat_map(|&(name, count)| {
            let id = card_id_by_name(name).unwrap_or_else(|| panic!("missing card {name:?}"));
            std::iter::repeat_n(id, count)
        })
        .collect()
}

fn step_registered_until_main1(owner: &mut FebSessionV1) {
    for _ in 0..32 {
        if owner.inner.game.step == Step::Main1
            && !crate::london_mulligan_v1::has_pending(&owner.inner.game)
        {
            return;
        }
        let actor = acting(owner);
        let view = owner
            .registered_decision_view_v1(actor)
            .unwrap()
            .expect("actor has registered view");
        let Some(NumericMenuV1::Native { actions }) = view.menu else {
            panic!("expected native opening menu");
        };
        let ordinal = actions
            .iter()
            .position(|row| {
                matches!(
                    row.action.semantic,
                    ActionSemanticV1::ChooseLondonMulligan {
                        mulligan: false,
                        ..
                    } | ActionSemanticV1::Pass { .. }
                )
            })
            .expect("expected keep or pass while advancing to Main1");
        let (_, token) = issued(owner, actor);
        owner.step(&token.unwrap(), ordinal).unwrap();
    }
    panic!("registered owner did not reach Main1");
}

#[test]
fn registered_owner_step_snapshot_restore_stale_tokens_privacy_and_shroud_both_seats() {
    let deck = premodern_ids(&[
        ("Forest", 26),
        ("Plains", 26),
        ("Argothian Enchantress", 4),
        ("True Believer", 4),
    ]);
    let sideboard = premodern_ids(&[("Swords to Plowshares", 4)]);
    let frozen = FebSessionV1::reset(460_701, PlayerSeatV1::P0).unwrap();
    assert_eq!(frozen.profile(), PROFILE_V2);
    assert!(frozen
        .registered_decision_view_v1(PlayerSeatV1::P0)
        .is_err());

    for first in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let first_player = native_seat(first);
        let other: PlayerSeatV1 = first_player.opponent().into();
        let mut owner = FebSessionV1::reset_registered_v1(
            [&deck, &deck],
            [sideboard.clone(), sideboard.clone()],
            460_702,
            first,
        )
        .unwrap();
        let foreign = FebSessionV1::reset_registered_v1(
            [&deck, &deck],
            [sideboard.clone(), sideboard.clone()],
            460_702,
            first,
        )
        .unwrap();
        assert_eq!(owner.profile(), REGISTERED_PROFILE_V1);
        assert!(owner.terminal_state_hash_v1().is_none());
        assert!(owner.inner.game.public_shroud_v1);
        assert!(owner.inner.game.engine.combat.foundations_v1.is_some());
        assert!(owner.inner.game.london_mulligans_v1.is_some());
        assert_eq!(
            crate::eternal_outside_game_v1::outside_the_game(&owner.inner.game, PlayerId::P0),
            sideboard.as_slice()
        );

        let (initial, token) = issued(&owner, first);
        let token = token.unwrap();
        assert_eq!(initial.profile, REGISTERED_PROFILE_V1);
        assert_eq!(initial.actor, first);
        assert_eq!(initial.actions.len(), 2);
        let human = owner.human_current(first).unwrap().unwrap();
        assert_eq!(human.profile, REGISTERED_PROFILE_V1);
        let (nonactor, authority) = issued(&owner, other);
        assert_eq!(nonactor.profile, REGISTERED_PROFILE_V1);
        assert!(authority.is_none() && nonactor.actions.is_empty());

        // Hidden-world privacy: swapping opponent hand and library cards leaves
        // every view for `first` unchanged.
        let mut paired = FebSessionV1::reset_registered_v1(
            [&deck, &deck],
            [sideboard.clone(), sideboard.clone()],
            460_702,
            first,
        )
        .unwrap();
        let opp_idx = first_player.opponent().index();
        let hand_card = paired.inner.game.players[opp_idx].hand[0];
        let lib_card = paired.inner.game.players[opp_idx]
            .library
            .iter()
            .copied()
            .find(|&id| {
                paired.inner.game.objects.get(id).card_def
                    != paired.inner.game.objects.get(hand_card).card_def
            })
            .unwrap();
        let a = paired.inner.game.objects.get(hand_card).card_def;
        let b = paired.inner.game.objects.get(lib_card).card_def;
        for (id, def) in [(hand_card, b), (lib_card, a)] {
            let obj = paired.inner.game.objects.get_mut(id);
            obj.card_def = def;
            obj.name = rl::card_name(def);
            obj.v4 = crate::state::ObjectStateV4::from_card_def(def);
        }
        assert_ne!(
            owner.inner.game.state_hash(),
            paired.inner.game.state_hash()
        );
        let (paired_view, _) = issued(&paired, first);
        assert_eq!(initial.observation, paired_view.observation);
        assert_eq!(initial.actions, paired_view.actions);
        assert_eq!(
            owner.registered_decision_view_v1(first).unwrap(),
            paired.registered_decision_view_v1(first).unwrap()
        );
        assert_eq!(
            owner.human_current(first).unwrap(),
            paired.human_current(first).unwrap()
        );

        // Snapshot, restore, foreign rejection, and stale token invalidation.
        let saved = owner.snapshot();
        let (_, foreign_token) = issued(&foreign, first);
        assert!(owner.step(&foreign_token.unwrap(), 0).is_err());
        assert!(owner.restore(&foreign.snapshot()).is_err());
        assert!(owner.step(&token, usize::MAX).is_err());
        assert_eq!(owner.inner.game.state_hash(), saved.inner.game.state_hash());

        let reg_view = owner.registered_decision_view_v1(first).unwrap().unwrap();
        let Some(NumericMenuV1::Native { actions }) = reg_view.menu else {
            panic!("expected London mulligan native menu");
        };
        let keep = actions
            .iter()
            .position(|row| {
                matches!(
                    row.action.semantic,
                    ActionSemanticV1::ChooseLondonMulligan {
                        mulligan: false,
                        ..
                    }
                )
            })
            .unwrap();
        owner.step(&token, keep).unwrap();
        assert_eq!(acting(&owner), other);
        owner.restore(&saved).unwrap();
        assert!(owner.step(&token, keep).is_err());
        let (restored, fresh) = issued(&owner, first);
        assert_eq!(restored.observation, initial.observation);
        assert_eq!(restored.actions, initial.actions);
        owner.step(&fresh.unwrap(), keep).unwrap();

        // Advance to Main1, place permanent shroud and player shroud on the
        // battlefield, and check both numeric and typed registered views.
        step_registered_until_main1(&mut owner);
        let enchantress = stage_deck_card(
            &mut owner.inner.game,
            first_player,
            "Argothian Enchantress",
            Zone::Battlefield,
        );
        let _believer = stage_deck_card(
            &mut owner.inner.game,
            first_player,
            "True Believer",
            Zone::Battlefield,
        );
        owner.inner.current = bind_next_for_profile(
            &mut owner.inner.game,
            &mut owner.inner.surface,
            owner.inner.step,
            OrderedProfileV1::Registered,
        );
        assert!(rl::observe_premodern_ordered_v1(
            &owner.inner.game,
            &owner.inner.surface,
            first_player,
            owner.inner.step
        )
        .is_err());
        for viewer in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
            let (numeric, _) = issued(&owner, viewer);
            assert_eq!(numeric.profile, REGISTERED_PROFILE_V1);
            let typed = owner.registered_decision_view_v1(viewer).unwrap().unwrap();
            assert_eq!(
                typed.observation.schema,
                crate::premodern_ordered_public_v1::NUMERIC_REGISTERED_SCHEMA_V1
            );
            let shroud = typed
                .observation
                .stable
                .unwrap()
                .projection
                .public_shroud
                .expect("registered scene reports public shroud");
            assert_eq!(
                shroud.permanents,
                vec![rl::card_ref(&owner.inner.game, enchantress).unwrap()]
            );
            let mut expected_players = [false, false];
            expected_players[first_player.index()] = true;
            assert_eq!(shroud.players, expected_players);
        }
    }
}

#[test]
fn registered_owner_casts_meddling_mage_names_via_menu_and_reports_in_scene_both_seats() {
    let deck = premodern_ids(&[
        ("Island", 24),
        ("Plains", 24),
        ("Meddling Mage", 4),
        ("Swords to Plowshares", 4),
        ("Birds of Paradise", 4),
    ]);
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let caster = native_seat(seat);
        let opponent: PlayerSeatV1 = caster.opponent().into();
        let mut owner = FebSessionV1::reset_registered_v1(
            [&deck, &deck],
            [Vec::new(), Vec::new()],
            460_703,
            seat,
        )
        .unwrap();
        step_registered_until_main1(&mut owner);

        let mage = stage_deck_card(&mut owner.inner.game, caster, "Meddling Mage", Zone::Hand);
        let _swords = stage_deck_card(
            &mut owner.inner.game,
            caster,
            "Swords to Plowshares",
            Zone::Hand,
        );
        // Ensure a legal creature target exists so Swords to Plowshares would
        // be castable if Meddling Mage did not prohibit it.
        let _bird = stage_deck_card(
            &mut owner.inner.game,
            caster.opponent(),
            "Birds of Paradise",
            Zone::Battlefield,
        );
        let mana = &mut owner.inner.game.players[caster.index()].mana_pool;
        mana[ManaColor::W.pool_index()] = 2;
        mana[ManaColor::U.pool_index()] = 1;
        owner.inner.current = bind_next_for_profile(
            &mut owner.inner.game,
            &mut owner.inner.surface,
            owner.inner.step,
            OrderedProfileV1::Registered,
        );

        // Cast Meddling Mage using numeric submission.
        let view = owner.registered_decision_view_v1(seat).unwrap().unwrap();
        let Some(NumericMenuV1::Native { actions }) = view.menu else {
            panic!("expected Main1 native menu");
        };
        let cast_ordinal = actions
            .iter()
            .position(|row| {
                matches!(
                    &row.action.semantic,
                    ActionSemanticV1::CastSpell { source, .. } if source.arena_id == mage.0
                )
            })
            .expect("Meddling Mage is castable");
        let (_, token) = issued(&owner, seat);
        owner.step(&token.unwrap(), cast_ordinal).unwrap();

        // Pass priority until the Meddling Mage entry naming menu appears.
        for _ in 0..8 {
            let actor = acting(&owner);
            let view = owner.registered_decision_view_v1(actor).unwrap().unwrap();
            let Some(NumericMenuV1::Native { actions }) = view.menu else {
                panic!("expected native menu while resolving Meddling Mage");
            };
            if actions.iter().any(|row| {
                matches!(
                    row.action.semantic,
                    ActionSemanticV1::ChooseMeddlingMageNameV1 { .. }
                )
            }) {
                break;
            }
            let pass = actions
                .iter()
                .position(|row| matches!(row.action.semantic, ActionSemanticV1::Pass { .. }))
                .unwrap();
            let (_, token) = issued(&owner, actor);
            owner.step(&token.unwrap(), pass).unwrap();
        }

        // Choose letter group "S", then "Swords to Plowshares" via numeric
        // ordinals (while Human view labels them as explicit Unsupported rows).
        for (expected_group, target_text) in [(false, "S"), (true, "Swords to Plowshares")] {
            assert_eq!(acting(&owner), seat);
            let (numeric, token) = issued(&owner, seat);
            let token = token.unwrap();
            assert_eq!(numeric.profile, REGISTERED_PROFILE_V1);
            let (opp_numeric, opp_token) = issued(&owner, opponent);
            assert!(opp_token.is_none() && opp_numeric.actions.is_empty());

            let human = owner.human_current(seat).unwrap().unwrap();
            assert_eq!(human.profile, REGISTERED_PROFILE_V1);
            assert_eq!(human.actions.len(), numeric.actions.len());
            assert!(human.actions.iter().all(|row| matches!(
                row,
                FebHumanActionV1::Unsupported { action_kind, .. }
                    if action_kind == "choose_meddling_mage_name_v1"
            )));
            assert!(owner.step_human(&token, 0).is_err());

            let typed = owner.registered_decision_view_v1(seat).unwrap().unwrap();
            let Some(NumericMenuV1::Native { actions }) = typed.menu else {
                panic!("expected Meddling Mage naming menu");
            };
            let ordinal = actions
                .iter()
                .position(|row| {
                    matches!(
                        &row.action.semantic,
                        ActionSemanticV1::ChooseMeddlingMageNameV1 {
                            group,
                            option_text,
                            ..
                        } if group.is_some() == expected_group && option_text == target_text
                    )
                })
                .unwrap_or_else(|| panic!("missing Mage option {target_text:?}"));

            let saved = owner.snapshot();
            owner.step(&token, ordinal).unwrap();
            owner.restore(&saved).unwrap();
            assert!(owner.step(&token, ordinal).is_err());
            let (_, fresh) = issued(&owner, seat);
            owner.step(&fresh.unwrap(), ordinal).unwrap();
        }

        // Meddling Mage is now on the battlefield, its chosen name appears in
        // both seats' scenes, and Swords to Plowshares cannot be cast.
        assert_eq!(owner.inner.game.objects.get(mage).zone, Zone::Battlefield);
        let mage_ref = rl::card_ref(&owner.inner.game, mage).unwrap();
        for viewer in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
            let (numeric, _) = issued(&owner, viewer);
            assert_eq!(numeric.profile, REGISTERED_PROFILE_V1);
            let typed = owner.registered_decision_view_v1(viewer).unwrap().unwrap();
            let names = typed
                .observation
                .stable
                .unwrap()
                .projection
                .meddling_mage_names
                .expect("registered scene reports Meddling Mage's chosen name");
            assert!(names
                .iter()
                .any(|entry| entry.source == mage_ref && entry.name == "Swords to Plowshares"));
        }
        let actor_view = owner.registered_decision_view_v1(seat).unwrap().unwrap();
        let Some(NumericMenuV1::Native { actions }) = actor_view.menu else {
            panic!("expected Main1 menu after Meddling Mage entered");
        };
        let swords_id = card_id_by_name("Swords to Plowshares").unwrap();
        assert!(!actions.iter().any(|row| matches!(
            &row.action.semantic,
            ActionSemanticV1::CastSpell { source, .. } if source.card_db_id == swords_id
        )));
    }
}

#[test]
fn registered_owner_reports_registered_halt_and_frozen_keeps_native_halt_both_seats() {
    use crate::engine::UnsupportedMechanic;

    let deck = premodern_ids(&[
        ("Island", 54),
        ("Volrath's Shapeshifter", 2),
        ("Masticore", 4),
    ]);
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let controller = native_seat(seat);
        let mut owner = FebSessionV1::reset_registered_v1(
            [&deck, &deck],
            [Vec::new(), Vec::new()],
            460_704,
            seat,
        )
        .unwrap();
        step_registered_until_main1(&mut owner);
        let host = stage_deck_card(
            &mut owner.inner.game,
            controller,
            "Volrath's Shapeshifter",
            Zone::Battlefield,
        );
        let _donor = stage_deck_card(
            &mut owner.inner.game,
            controller,
            "Masticore",
            Zone::Graveyard,
        );
        assert_eq!(
            owner.inner.game.engine.halted,
            Some((UnsupportedMechanic::FullTextDonorOutsideSetV1, host))
        );
        owner.inner.current = bind_next_for_profile(
            &mut owner.inner.game,
            &mut owner.inner.surface,
            owner.inner.step,
            OrderedProfileV1::Registered,
        );
        let host_ref = rl::card_ref(&owner.inner.game, host).unwrap();
        for viewer in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
            assert!(matches!(
                owner.current(viewer).unwrap(),
                FebCurrentV1::RegisteredHaltV1 {
                    mechanic: UnsupportedMechanic::FullTextDonorOutsideSetV1,
                    source: Some(source),
                } if source == host_ref
            ));
            assert!(owner.human_current(viewer).unwrap().is_none());
            assert!(owner.registered_decision_view_v1(viewer).unwrap().is_none());
        }
        assert!(owner.terminal_state_hash_v1().is_none());
        // The frozen JSONL projection maps a registered halt to `native_halt`,
        // never `unsupported_numeric_projection`.
        let wire = crate::premodern_ordered_public_v1::feb_jsonl::fixture_wire_state(&owner);
        assert_eq!(wire["state_type"], "native_halt");

        // A non-public halt source (e.g. a card in hand) reports `source: None`
        // so hidden identities never cross the public halt boundary.
        let hidden = owner.inner.game.players[controller.index()].hand[0];
        owner.inner.game.engine.halted =
            Some((UnsupportedMechanic::FullTextDonorOutsideSetV1, hidden));
        for viewer in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
            assert!(matches!(
                owner.current(viewer).unwrap(),
                FebCurrentV1::RegisteredHaltV1 {
                    mechanic: UnsupportedMechanic::FullTextDonorOutsideSetV1,
                    source: None,
                }
            ));
        }

        // The frozen owner never returns `RegisteredHaltV1`: it keeps `NativeHalt`.
        let mut frozen = main_phase_owner(460_705, seat);
        let frozen_host = stage_deck_card(
            &mut frozen.inner.game,
            controller,
            "Volrath's Shapeshifter",
            Zone::Battlefield,
        );
        frozen.inner.game.engine.halted =
            Some((UnsupportedMechanic::FullTextDonorOutsideSetV1, frozen_host));
        frozen.inner.current = bind_next(
            &mut frozen.inner.game,
            &mut frozen.inner.surface,
            frozen.inner.step,
        );
        for viewer in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
            assert!(matches!(
                frozen.current(viewer).unwrap(),
                FebCurrentV1::NativeHalt
            ));
        }
    }
}

#[test]
fn ordered_register_refuses_volrath_without_profile_and_rl_session_refuses_outside_volrath() {
    use crate::eternal_bo3_v1::{EternalBo3ErrorV1, EternalFormatV1, EternalRegisteredDeckV1};
    use crate::rl_session::{RlEpisodeSessionV1, RlSessionErrorCode};

    let volrath = card_id_by_name("Volrath's Shapeshifter").unwrap();
    let island = card_id_by_name("Island").unwrap();
    let extrapolate = card_id_by_name("Extrapolate the Impossible").unwrap();

    // Volrath's Shapeshifter is Full and requires the ordered-graveyard
    // profile: ordinary registration refuses it with `OrderedGraveyardSetup`,
    // while ordered-graveyard registration admits it.
    let mut with_volrath = vec![island; 58];
    with_volrath.extend([volrath; 2]);
    assert!(matches!(
        EternalRegisteredDeckV1::new_v1(
            EternalFormatV1::Premodern,
            "ordinary-volrath",
            with_volrath.clone(),
            Vec::new(),
            None,
        ),
        Err(EternalBo3ErrorV1::OrderedGraveyardSetup { reason })
            if reason.contains("Volrath's Shapeshifter")
    ));
    EternalRegisteredDeckV1::new_with_ordered_graveyard_v1(
        EternalFormatV1::Premodern,
        "ordered-volrath",
        with_volrath,
        Vec::new(),
        None,
    )
    .unwrap();

    // Schema 5 reset refuses a Shapeshifter outside the game in either seat
    // (closing the Extrapolate the Impossible route) while admitting ordinary
    // outside-the-game sideboards without a Shapeshifter.
    let mut main = vec![island; 56];
    main.extend([extrapolate; 4]);
    let clean_sideboard = premodern_ids(&[("Hydroblast", 4), ("Dominate", 1)]);
    for seat in [0usize, 1] {
        let mut outside = [clean_sideboard.clone(), clean_sideboard.clone()];
        outside[seat].push(volrath);
        let error =
            match RlEpisodeSessionV1::reset_with_custom_decks_companions_london_and_shroud_v1(
                460,
                460_706,
                65_536,
                65_536,
                ["extrapolate-0".into(), "extrapolate-1".into()],
                [main.as_slice(), main.as_slice()],
                [None, None],
                Some(outside),
                PriorityModeV1::EngineWindowsV1,
                true,
                true,
                true,
            ) {
                Ok(_) => panic!("outside-the-game Volrath must be refused in seat {seat}"),
                Err(error) => error,
            };
        assert_eq!(error.code, RlSessionErrorCode::UnsupportedDeck);
        assert!(
            error
                .message
                .contains("requires the ordered graveyard owner"),
            "unexpected message: {}",
            error.message
        );
    }
    assert!(
        RlEpisodeSessionV1::reset_with_custom_decks_companions_london_and_shroud_v1(
            460,
            460_707,
            65_536,
            65_536,
            ["extrapolate-0".into(), "extrapolate-1".into()],
            [main.as_slice(), main.as_slice()],
            [None, None],
            Some([clean_sideboard.clone(), clean_sideboard]),
            PriorityModeV1::EngineWindowsV1,
            true,
            true,
            true,
        )
        .is_ok()
    );
}
