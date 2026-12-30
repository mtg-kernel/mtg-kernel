#![cfg(any(
    feature = "eternal-fixtures",
    all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )
))]
use super::*;
use crate::policy_observation_v6::tests::put;

fn at_bound<T: std::fmt::Debug>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> ((GameState, T), (GameState, T)) {
    use crate::event_history_v1::StepBudgetV1;
    use crate::step_bound_v1::{
        late_charges_v1, late_writes_v1, steps_since_decision_v1, STEP_BOUND_V1,
    };

    let start = state.engine.event_history.len();
    let find = |branch: &GameState| {
        branch
            .engine
            .event_history
            .range_v2(start..)
            .iter()
            .position(&receipt)
            .expect("the pilot commits the named receipt")
    };
    let start_at = |steps| {
        let mut branch = state.clone();
        branch
            .engine
            .event_history
            .set_step_budget_v1(StepBudgetV1 {
                steps,
                ..StepBudgetV1::default()
            });
        branch
    };
    let mut pilot = start_at(0);
    let piloted = run(&mut pilot);
    assert_eq!(pilot.engine.halted, None, "{piloted:?}");
    let index = start + find(&pilot);
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=4096).contains(&cost));

    let mut fit = start_at(STEP_BOUND_V1 - cost);
    let completed = run(&mut fit);
    assert_eq!(fit.engine.halted, None, "{completed:?}");
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, pilot, "the exact fit completes like the pilot");
    for remaining in 0..cost {
        let mut crossed = start_at(STEP_BOUND_V1 - remaining);
        late_charges_v1::take();
        late_writes_v1::take();
        let stopped = run(&mut crossed);
        let charges = late_charges_v1::take();
        let writes = late_writes_v1::take();
        if !crossed
            .engine
            .event_history
            .get(index)
            .is_some_and(&receipt)
        {
            continue;
        }
        assert_eq!(crossed.engine.event_history.len(), index + 1);
        assert_eq!(
            crossed.engine.event_history.range_v2(start..index + 1),
            pilot.engine.event_history.range_v2(start..index + 1)
        );
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        assert!(charges.is_empty(), "charges after crossing: {charges:?}");
        assert!(writes.is_empty(), "writes after crossing: {writes:?}");
        let mut terminal = crossed.clone();
        assert_eq!(advance_until_decision(&mut terminal), bound_halt(source));
        assert_eq!(terminal.engine.event_history.len(), index + 1);
        return ((fit, completed), (crossed, stopped));
    }
    panic!("the selected receipt never crossed");
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
mod limited {
    use super::*;
    use crate::fake_your_own_death_v50::spell_custody::JournalV50;
    use crate::fishing_pole_v39::lifecycle::JournalV39;

    /// A crossing in the checkpoint after a resolution names the item that
    /// resolved (lead ruling, round 16).
    fn resolving_source(state: &GameState) -> ObjectId {
        state.stack.last().expect("an item resolves").source
    }

    #[test]
    fn legend_departure_receipt_crossing_stops_before_building_the_move_batch() {
        let mut state = world();
        let equipped = put(&mut state, P0, "Zul Ashur, Lich Lord", Zone::Battlefield);
        put(&mut state, P0, "High Fae Trickster", Zone::Battlefield);
        let rod = put(&mut state, P0, "Black Mage's Rod", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        activate(&mut state, rod, 0);
        before_resolution(
            &mut state,
            rod,
            StackItemKind::ActivatedAbility,
            &[Target::Object(equipped)],
        );
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::CastSpellOrPass { .. }
        ));
        assert!(state.objects.get(equipped).attachments.contains(&rod));

        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        let keep = put(&mut state, P0, "Zul Ashur, Lich Lord", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, bolt);
        assert!(
            matches!(advance_until_decision(&mut state), Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Player(P1)))
        );
        step(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 2;
        cast(&mut state, keep);
        before_resolution(&mut state, keep, StackItemKind::Spell, &[]);
        assert!(
            matches!(answer_and_advance(&mut state, Action::Pass), Decision::ChooseLegendPermanent { candidates, .. }
            if candidates.contains(&equipped) && candidates.contains(&keep))
        );
        assert_eq!(state.stack.last().unwrap().source, equipped);

        let ((fit, _), (crossed, _)) = at_bound(
            &state,
            keep,
            |state| answer_and_advance(state, Action::ChooseLegendPermanent(keep)),
            |event| matches!(event, CommittedEvent::EquipmentDamageDepartureV4 { .. }),
        );
        assert_eq!(fit.objects.get(equipped).zone, Zone::Graveyard);
        assert_eq!(crossed.objects.get(equipped).zone, Zone::Battlefield);
    }

    #[test]
    fn equipment_departure_crossing_stops_before_the_lethal_damage_batch() {
        let mut state = world();
        let equipped = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let rod = put(&mut state, P0, "Black Mage's Rod", Zone::Battlefield);
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        let response = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        activate(&mut state, rod, 0);
        before_resolution(
            &mut state,
            rod,
            StackItemKind::ActivatedAbility,
            &[Target::Object(equipped)],
        );
        step(&mut state, Action::Pass).unwrap();
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[P1.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, bolt);
        assert!(state.objects.get(equipped).attachments.contains(&rod));
        before_resolution(
            &mut state,
            equipped,
            StackItemKind::TriggeredAbility,
            &[Target::Player(P1)],
        );
        // Kill the creature while its granted trigger is waiting.
        cast(&mut state, response);
        before_resolution(
            &mut state,
            response,
            StackItemKind::Spell,
            &[Target::Object(equipped)],
        );
        let (fit, crossed) = resolve_at_bound(&state, response, |event| {
            matches!(event, CommittedEvent::EquipmentDamageDepartureV4 { .. })
        });
        assert_eq!(fit.objects.get(equipped).zone, Zone::Graveyard);
        assert_eq!(fit.stack.last().unwrap().source, equipped);
        assert_eq!(crossed.objects.get(equipped).zone, Zone::Battlefield);
        assert_eq!(crossed.objects.get(equipped).damage, 3);
    }

    #[test]
    fn muldrotha_stops_at_the_menu_selection_and_paid_play_for_both_routes() {
        use crate::engine::muldrotha_v1::tests::{paid, priority, ready, tapped};

        let mut initial = ready(P0, "Forest");
        let land = put(&mut initial, P0, "Forest", Zone::Graveyard);
        let spell = put(&mut initial, P0, "Llanowar Elves", Zone::Graveyard);
        let source = paid(&mut initial, P0);
        priority(&mut initial, P0);
        for (card, play) in [
            (land, Action::PlayLand(land)),
            (spell, Action::CastSpell(spell)),
        ] {
            let ((_, offered), (unoffered, stopped)) = at_bound(
                &initial,
                card,
                |state| answer_and_advance(state, play.clone()),
                |event| {
                    matches!(event, CommittedEvent::MuldrothaOptionsV1 { options }
                    if options.card.object == card && options.permissions.len() == 1
                    && options.permissions[0].source.source == source)
                },
            );
            assert!(
                matches!(offered, Decision::ChooseEffectOption { source, option_count: 1, .. } if source == card)
            );
            assert_eq!(stopped, bound_halt(card));
            assert!(unoffered.engine.muldrotha_v1.0.is_none());
            assert_eq!(unoffered.objects.get(card).zone, Zone::Graveyard);

            let mut state = initial.clone();
            step(&mut state, play).unwrap();
            assert_eq!(advance_until_decision(&mut state), offered);
            let choose =
                |state: &mut GameState| answer_and_advance(state, Action::ChooseEffectOption(0));
            let ((_, _), (unplayed, stopped)) = at_bound(&state, card, choose, |event| {
                matches!(event, CommittedEvent::MuldrothaSelectedV1 { .. })
            });
            assert_eq!(stopped, bound_halt(card));
            assert_eq!(unplayed.engine.muldrotha_v1, state.engine.muldrotha_v1);
            assert_eq!(unplayed.objects.get(card).zone, Zone::Graveyard);
            assert!(unplayed.stack.is_empty());
            assert_eq!(tapped(&unplayed, P0), tapped(&state, P0));

            let ((fit, completed), (crossed, stopped)) = at_bound(&state, card, choose, |event| {
                matches!(event, CommittedEvent::MuldrothaPlayedV1 { played }
                    if played.card.object == card && played.permission.source.source == source)
            });
            assert!(matches!(
                completed,
                Decision::CastSpellOrPass { player: P0, .. }
            ));
            assert!(fit.engine.muldrotha_v1.0.is_none());
            assert_eq!(stopped, bound_halt(card));
            if card == land {
                assert_eq!(fit.players[P0.index()].lands_played_this_turn, 1);
                assert_eq!(crossed.players[P0.index()].lands_played_this_turn, 0);
                assert_eq!(crossed.objects.get(card).zone, Zone::Battlefield);
                assert_eq!(crossed.engine.muldrotha_v1.0.unwrap().selected, Some(0));
            } else {
                assert!(published(&fit, card));
                assert!(!published(&crossed, card));
                assert_eq!(crossed.objects.get(card).zone, Zone::Stack);
                assert_eq!(tapped(&crossed, P0), tapped(&state, P0) + 1);
            }
        }
    }

    fn published(state: &GameState, card: ObjectId) -> bool {
        state
            .engine
            .event_history
            .iter()
            .any(|event| matches!(event, CommittedEvent::SpellCast { spell, .. } if *spell == card))
    }

    #[test]
    fn omniscience_and_eaten_alive_stop_before_payment_binding_or_publication() {
        let mut state = world();
        put(&mut state, P0, "Omniscience", Zone::Battlefield);
        let own = put(&mut state, P0, "Axgard Cavalry", Zone::Battlefield);
        let target = put(&mut state, P1, "Axgard Cavalry", Zone::Battlefield);
        let spell = put(&mut state, P0, "Eaten Alive", Zone::Hand);
        let black = ManaColor::B.pool_index();
        state.players[P0.index()].mana_pool[black] = 5;
        assert!(
            matches!(advance_until_decision(&mut state), Decision::CastSpellOrPass { castable_spells, .. }
            if castable_spells.contains(&spell))
        );
        let ((_, offered), (unannounced, stopped)) = at_bound(
            &state,
            spell,
            |state| answer_and_advance(state, Action::CastSpell(spell)),
            |event| matches!(event, CommittedEvent::OmniscienceCastOptionsV1 { .. }),
        );
        assert_eq!(stopped, bound_halt(spell));
        assert!(unannounced.stack.is_empty());
        assert_eq!(unannounced.objects.get(spell).zone, Zone::Hand);
        assert_eq!(
            offered,
            Decision::ChooseEffectOption {
                player: P0,
                source: spell,
                option_count: 2
            }
        );

        step(&mut state, Action::CastSpell(spell)).unwrap();
        assert_eq!(advance_until_decision(&mut state), offered);
        // Omniscience waives the printed cost. Eaten Alive still needs the
        // additional payment, with both the sacrifice and mana options live.
        step(&mut state, Action::ChooseEffectOption(1)).unwrap();
        assert!(
            matches!(advance_until_decision(&mut state), Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(target)))
        );
        step(&mut state, Action::ChooseTarget(Target::Object(target))).unwrap();
        assert_eq!(advance_until_decision(&mut state), offered);
        for stage in 0..3 {
            let ((fit, completed), (crossed, stopped)) = at_bound(
                &state,
                spell,
                |state| answer_and_advance(state, Action::ChooseEffectOption(1)),
                |event| {
                    matches!(
                        (stage, event),
                        (0, CommittedEvent::MandatoryCastPaymentInputV1 { .. })
                            | (1, CommittedEvent::OmniscienceCastSelectedV1 { .. })
                            | (2, CommittedEvent::MandatoryCastPaymentV1 { .. })
                    )
                },
            );
            assert!(matches!(
                completed,
                Decision::CastSpellOrPass { player: P0, .. }
            ));
            assert_eq!(fit.players[P0.index()].mana_pool[black], 1);
            assert_eq!(fit.objects.get(own).zone, Zone::Battlefield);
            assert!(published(&fit, spell));
            assert_eq!(stopped, bound_halt(spell));
            assert_eq!(
                crossed.players[P0.index()].mana_pool[black],
                if stage == 0 { 5 } else { 1 }
            );
            assert_eq!(
                crossed
                    .objects
                    .get(spell)
                    .v4
                    .finalized_cast_binding
                    .is_some(),
                stage == 2
            );
            assert!(!published(&crossed, spell));
        }
    }

    #[test]
    fn greatwurm_graveyard_payment_stops_on_either_side_of_the_six_debits() {
        let mut state = world();
        let donor = put(&mut state, P0, "Axgard Cavalry", Zone::Battlefield);
        state.objects.get_mut(donor).counters.plus1_plus1 = 6;
        let spell = put(&mut state, P0, "Quilled Greatwurm", Zone::Graveyard);
        let green = ManaColor::G.pool_index();
        state.players[P0.index()].mana_pool[green] = 6;
        cast(&mut state, spell);
        for selected in 0..6 {
            assert_eq!(
                advance_until_decision(&mut state),
                Decision::ChooseEffectOption {
                    player: P0,
                    source: spell,
                    option_count: 1
                }
            );
            if selected < 5 {
                step(&mut state, Action::ChooseEffectOption(0)).unwrap();
            }
        }
        for paid in [false, true] {
            let ((fit, _), (crossed, stopped)) = at_bound(
                &state,
                spell,
                |state| answer_and_advance(state, Action::ChooseEffectOption(0)),
                |event| {
                    matches!(
                        (paid, event),
                        (false, CommittedEvent::GreatwurmCounterInputV1 { .. })
                            | (true, CommittedEvent::GreatwurmCounterPaymentV1 { .. })
                    )
                },
            );
            assert!(published(&fit, spell));
            assert_eq!(fit.objects.get(donor).counters.plus1_plus1, 0);
            assert_eq!(fit.players[P0.index()].mana_pool[green], 0);
            assert_eq!(stopped, bound_halt(spell));
            assert_eq!(
                crossed.objects.get(donor).counters.plus1_plus1,
                if paid { 0 } else { 6 }
            );
            assert_eq!(
                crossed.players[P0.index()].mana_pool[green],
                if paid { 0 } else { 6 }
            );
            assert!(!published(&crossed, spell));
        }
    }

    #[test]
    fn edict_mana_crossing_stops_before_the_spell_is_published() {
        let mut state = world();
        let edict = put(&mut state, P0, "Blasphemous Edict", Zone::Hand);
        let black = ManaColor::B.pool_index();
        state.players[P0.index()].mana_pool[black] = 5;
        cast(&mut state, edict);
        let ((fit, _), (crossed, stopped)) = at_bound(
            &state,
            edict,
            advance_until_decision_in_driver_v1,
            |event| {
                matches!(event, CommittedEvent::BlasphemousEdictReceiptV1 { journal }
                if matches!(journal.as_ref(), crate::edict_receipts_v1::JournalV1::ManaCommitted { .. }))
            },
        );
        assert!(published(&fit, edict));
        assert_eq!(stopped, bound_halt(edict));
        assert_eq!(crossed.players[P0.index()].mana_pool[black], 0);
        assert!(!published(&crossed, edict));
        assert!(crossed
            .objects
            .get(edict)
            .v4
            .finalized_cast_binding
            .is_none());
    }

    #[test]
    fn conqueror_borrow_crossing_stops_before_the_actual_gain() {
        let mut state = world();
        let conqueror = put(&mut state, P0, "Bloodthirsty Conqueror", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 5;
        cast(&mut state, conqueror);
        before_resolution(&mut state, conqueror, StackItemKind::Spell, &[]);
        step(&mut state, Action::Pass).unwrap();
        let drake = put(&mut state, P0, "Drake Hatcher", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 2;
        cast(&mut state, drake);
        before_resolution(&mut state, drake, StackItemKind::Spell, &[]);
        step(&mut state, Action::Pass).unwrap();
        assert!(crate::drake_hatcher_v1::custody::relevant(&state));

        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, bolt);
        before_resolution(
            &mut state,
            bolt,
            StackItemKind::Spell,
            &[Target::Player(P1)],
        );
        step(&mut state, Action::Pass).unwrap();
        before_resolution(&mut state, conqueror, StackItemKind::TriggeredAbility, &[]);
        let (fit, crossed) = resolve_at_bound(&state, conqueror, |event| {
            matches!(event, CommittedEvent::ConquerorGainReplayBorrowV49 { .. })
        });
        assert_eq!(
            fit.players[P0.index()].life,
            state.players[P0.index()].life + 3
        );
        assert_eq!(
            crossed.players[P0.index()].life,
            state.players[P0.index()].life
        );
    }

    fn next_trigger_after_pass(state: &mut GameState) -> ObjectId {
        if let Decision::OrderTriggers { pending, .. } = answer_and_advance(state, Action::Pass) {
            answer_and_advance(state, Action::OrderTriggers((0..pending.len()).collect()));
        }
        state
            .stack
            .last()
            .expect("genuine collected trigger")
            .source
    }

    #[test]
    fn edict_regular_marker_crossing_stops_before_the_owned_sacrifice_receipt() {
        use crate::event_history_v1::StepBudgetV1;
        use crate::step_bound_v1::{
            late_charges_v1, late_writes_v1, steps_since_decision_v1, STEP_BOUND_V1,
        };

        let mut state = world();
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let edict = put(&mut state, P0, "Blasphemous Edict", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 5;
        cast(&mut state, edict);
        before_resolution(&mut state, edict, StackItemKind::Spell, &[]);
        let start = state.engine.event_history.len();
        let seed = |state: &GameState, steps| {
            let mut branch = state.clone();
            branch
                .engine
                .event_history
                .set_step_budget_v1(StepBudgetV1 {
                    steps,
                    ..StepBudgetV1::default()
                });
            branch
        };
        let mut pilot = seed(&state, 0);
        assert_eq!(
            resolve_top_of_stack(&mut pilot),
            ResolutionProgress::Complete
        );
        let cost = steps_since_decision_v1(&pilot);
        let first_marker = pilot.engine.event_history.range_v2(start..).iter().position(|event| {
            matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == elf)
        }).expect("the Edict commits its standard sacrifice marker");

        let mut fit = seed(&state, STEP_BOUND_V1 - cost);
        assert_eq!(resolve_top_of_stack(&mut fit), ResolutionProgress::Complete);
        assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
        assert_eq!(fit, pilot);

        // One program step precedes the staged batch's journal prefix.
        let receipt_step = 2 + first_marker as u64;
        let mut crossed = seed(&state, STEP_BOUND_V1 + 1 - receipt_step);
        late_charges_v1::take();
        late_writes_v1::take();
        let _ = resolve_top_of_stack(&mut crossed);
        assert!(late_charges_v1::take().is_empty());
        assert!(late_writes_v1::take().is_empty());
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        assert_eq!(crossed.engine.event_history, state.engine.event_history);
        assert_eq!(crossed.objects.get(elf).zone, Zone::Battlefield);
        assert_eq!(advance_until_decision(&mut crossed), bound_halt(edict));
    }

    #[test]
    fn banishing_light_collection_crossing_does_not_build_a_pending_trigger() {
        let mut state = world();
        let light = put(&mut state, P0, "Banishing Light", Zone::Hand);
        let target = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 3;
        cast(&mut state, light);
        before_resolution(&mut state, light, StackItemKind::Spell, &[]);
        let ((_, decision), (crossed, _)) = at_bound(
            &state,
            light,
            |state| answer_and_advance(state, Action::Pass),
            |event| matches!(event, CommittedEvent::BanishingCollectedV1 { source } if source.source == light),
        );
        assert!(
            matches!(decision, Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&Target::Object(target)))
        );
        assert!(crossed.engine.pending_triggers.is_empty());
    }

    // Exercise the expiration hook itself. The outer driver would settle a
    // latched crossing and could mask a spurious InvalidEffectContinuation.
    fn cleanup_pair(
        state: &GameState,
        receipt: impl Fn(&CommittedEvent) -> bool,
    ) -> (GameState, GameState) {
        let ((fit, completed), (crossed, stopped)) =
            at_bound(state, ObjectId(0), expire_cleanup_effects_v1, receipt);
        assert_eq!(completed, Ok(()));
        assert_eq!(stopped, Ok(()));
        assert!(crossed.engine.halted.is_none());
        (fit, crossed)
    }

    fn invalid_cleanup(mut state: GameState) {
        assert_eq!(expire_cleanup_effects_v1(&mut state), Err(()));
        assert_eq!(
            state.engine.halted,
            Some((UnsupportedMechanic::InvalidEffectContinuation, ObjectId(0)))
        );
        assert!(!crate::step_bound_v1::work_exceeded_v1(&state));
    }

    #[test]
    fn gourmand_cleanup_stops_before_clearing_the_paid_restriction() {
        let mut state = world();
        let source = put(&mut state, P0, "Vampire Gourmand", Zone::Battlefield);
        let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        state.step = Step::DeclareAttackers;
        issue_and_step_for_test(&mut state, Action::DeclareAttackers(vec![source])).unwrap();
        let mut sacrificed = false;
        for _ in 0..16 {
            let action = match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseEffectTargets { source: id, .. } if id == source && !sacrificed => {
                    sacrificed = true;
                    Action::ChooseEffectTarget(Target::Object(other))
                }
                Decision::ChooseEffectTargets {
                    source: id,
                    can_finish: true,
                    ..
                } if id == source => Action::FinishEffectSelection,
                other => panic!("{other:?}"),
            };
            step(&mut state, action).unwrap();
        }
        assert_eq!(state.objects.get(other).zone, Zone::Graveyard);
        assert!(crate::vampire_gourmand_v1::cant_be_blocked(&state, source));
        pass_to_step_end(&mut state, P0, Step::End);
        state.step = Step::Cleanup;
        assert!(!state.engine.until_end_of_turn.is_empty());
        let (fit, start) = cleanup_pair(&state, |e| {
            matches!(e, CommittedEvent::VampireGourmandCleanupV2 { .. })
        });
        let (_, last) = cleanup_pair(&state, |e| {
            matches!(e, CommittedEvent::VampireGourmandExpiredV2 { .. })
        });
        assert!(fit.engine.until_end_of_turn.is_empty());
        for branch in [start, last] {
            assert_eq!(
                branch.engine.until_end_of_turn,
                state.engine.until_end_of_turn
            );
        }
        state.engine.until_end_of_turn.clear();
        invalid_cleanup(state);
    }

    #[test]
    fn strongbox_cleanup_stops_before_removing_the_next_turn_permission() {
        let mut state = world();
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        state.step = Step::DeclareAttackers;
        issue_and_step_for_test(&mut state, Action::DeclareAttackers(vec![elf])).unwrap();
        for _ in 0..40 {
            let action = match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { player: P0, .. } if state.step == Step::Main2 => break,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                other => panic!("{other:?}"),
            };
            step(&mut state, action).unwrap();
        }
        assert_eq!(state.step, Step::Main2);
        let raider = put(&mut state, P0, "Strongbox Raider", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 2;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        cast(&mut state, raider);
        for _ in 0..16 {
            let action = match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    Action::ChooseEffectTarget(legal_targets[0])
                }
                other => panic!("{other:?}"),
            };
            step(&mut state, action).unwrap();
        }
        crate::policy_observation_v6::tests::advance_to_next_main_for(&mut state, P0);
        pass_to_step_end(&mut state, P0, Step::End);
        assert_eq!(state.engine.exile_play_permissions.len(), 1);
        assert!(matches!(
            state.engine.exile_play_permissions[0].expiry,
            PlayPermissionExpiry::UntilHoldersNextTurn {
                holder_turn_started: true
            }
        ));
        state.step = Step::Cleanup;
        let (fit, start) = cleanup_pair(&state, |e| {
            matches!(e, CommittedEvent::StrongboxPermissionCleanupV1 { .. })
        });
        let (_, last) = cleanup_pair(&state, |e| {
            matches!(e, CommittedEvent::StrongboxPermissionExpiredV1 { .. })
        });
        assert!(fit.engine.exile_play_permissions.is_empty());
        for branch in [start, last] {
            assert_eq!(
                branch.engine.exile_play_permissions,
                state.engine.exile_play_permissions
            );
        }
        state.engine.exile_play_permissions.clear();
        invalid_cleanup(state);
    }

    #[test]
    fn ajani_counter_crossing_stops_before_completing_the_loyalty_ability() {
        use crate::ajani_full_v42::lifecycle::JournalV42;
        let mut state = world();
        let ajani = put(&mut state, P0, "Ajani, Caller of the Pride", Zone::Hand);
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 3;
        cast(&mut state, ajani);
        before_resolution(&mut state, ajani, StackItemKind::Spell, &[]);
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        assert_eq!(state.objects.get(ajani).zone, Zone::Battlefield);
        activate(&mut state, ajani, 0);
        before_resolution(
            &mut state,
            ajani,
            StackItemKind::ActivatedAbility,
            &[Target::Object(elf)],
        );
        let item = state.stack.last().unwrap();
        let closed = |e: &CommittedEvent| {
            matches!(e, CommittedEvent::AjaniJournalV42 { journal }
            if matches!(journal.as_ref(), JournalV42::Closed { .. }))
        };
        let operation = |e: &CommittedEvent| {
            matches!(e, CommittedEvent::AjaniJournalV42 { journal }
            if matches!(journal.as_ref(), JournalV42::Operation { .. }))
        };
        let start = state.engine.event_history.len();
        for cut in 0..3 {
            let (fit, crossed) = resolve_at_bound(&state, ajani, |e| match cut {
                0 => {
                    matches!(e, CommittedEvent::PlusOneCountersAdded { object, .. } if *object == elf)
                }
                1 => operation(e),
                _ => closed(e),
            });
            for branch in [&fit, &crossed] {
                assert_eq!(branch.objects.get(elf).counters.plus1_plus1, 1);
            }
            let complete = fit.engine.event_history.range_v2(start..);
            assert!(complete.iter().any(operation) && complete.iter().any(closed));
            let stopped = crossed.engine.event_history.range_v2(start..);
            assert_eq!(stopped.iter().any(operation), cut >= 1);
            assert_eq!(stopped.iter().any(closed), cut == 2);
        }

        // Countering the same paid activation writes its own operation and
        // closure without placing a counter on the target.
        for close in [false, true] {
            let ((fit, removed), (crossed, stopped)) = at_bound(
                &state,
                ajani,
                |branch| match counter_stack_item_by_id(branch, item.v4.stack_item_id) {
                    Ok(removed) => removed,
                    Err(crate::step_bound_v1::StopV1::Crossed(crossing)) => {
                        assert_eq!(branch.engine.halted, None);
                        crossing.settle_at(branch, ajani);
                        None
                    }
                    Err(other) => panic!("unexpected counter refusal {other:?}"),
                },
                |e| if close { closed(e) } else { operation(e) },
            );
            assert_eq!(removed.as_ref(), Some(item));
            assert!(stopped.is_none());
            for branch in [&fit, &crossed] {
                assert!(branch.stack.is_empty());
                assert_eq!(branch.objects.get(elf).counters.plus1_plus1, 0);
            }
            assert!(fit
                .engine
                .event_history
                .range_v2(start..)
                .iter()
                .any(closed));
            assert_eq!(
                crossed
                    .engine
                    .event_history
                    .range_v2(start..)
                    .iter()
                    .any(closed),
                close
            );
        }
    }

    #[test]
    fn ajani_cleanup_input_crossing_cannot_commit_the_second_receipt() {
        use crate::ajani_full_v42::lifecycle::JournalV42;
        use crate::engine::time_stop_v1::tests as paid;
        let mut state = paid::ready(P0);
        let ajani = paid::cast(&mut state, P0, "Ajani, Caller of the Pride", &[], 3);
        paid::finish(&mut state);
        let target = paid::cast(&mut state, P0, "Axgard Cavalry", &[], 2);
        paid::finish(&mut state);
        paid::priority(&mut state, P0);
        activate(&mut state, ajani, 1);
        issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(target))).unwrap();
        paid::finish(&mut state);
        assert!(has_effective_keyword(
            &state,
            target,
            card_def::Keywords::DOUBLE_STRIKE
        ));
        pass_to_step_end(&mut state, P0, Step::End);
        let (fit, crossed) = resolve_at_bound(
            &state,
            ObjectId(0),
            |e| matches!(e, CommittedEvent::AjaniJournalV42 { journal } if matches!(journal.as_ref(), JournalV42::CleanupInput { .. })),
        );
        assert_eq!(
            crossed.engine.until_end_of_turn,
            state.engine.until_end_of_turn
        );
        assert!(!has_effective_keyword(
            &fit,
            target,
            card_def::Keywords::DOUBLE_STRIKE
        ));
        resolve_at_bound(
            &state,
            ObjectId(0),
            |e| matches!(e, CommittedEvent::AjaniJournalV42 { journal } if matches!(journal.as_ref(), JournalV42::Cleanup { .. })),
        );
    }

    #[test]
    fn sphinx_cleanup_crossing_stops_before_zul_ashur_marks_cleanup() {
        use crate::effect::sphinx_lore_v1::{tests as paid, JournalV1};
        let (mut state, _, bolt, _) = paid::scenario(P0, "Lightning Bolt");
        let grant = paid::install(&mut state, P0, bolt);
        let zul = put(&mut state, P0, "Zul Ashur, Lich Lord", Zone::Battlefield);
        let zombie = put(&mut state, P0, "Soul-Shackled Zombie", Zone::Graveyard);
        activate(&mut state, zul, 0);
        before_resolution(
            &mut state,
            zul,
            StackItemKind::ActivatedAbility,
            &[Target::Object(zombie)],
        );
        step(&mut state, Action::Pass).unwrap();
        pass_to_step_end(&mut state, P0, Step::End);
        let start = state.engine.event_history.len();
        let (fit, crossed) = resolve_at_bound(
            &state,
            ObjectId(0),
            |e| matches!(e, CommittedEvent::SphinxLoreV1 { journal: JournalV1::Cleanup { installations, .. } } if installations.contains(&grant)),
        );
        let entered = |s: &GameState| {
            s.engine
                .event_history
                .range_v2(start..)
                .iter()
                .any(|e| matches!(e, CommittedEvent::ZulAshurCleanupEnteredV1 { .. }))
        };
        assert!(entered(&fit));
        assert!(!entered(&crossed));
    }

    #[test]
    fn ashroot_cleanup_crossings_stop_before_later_expiries() {
        use crate::ashroot_dispatch_v2::JournalV2;
        let mut state = world();
        let attackers = [
            put(&mut state, P0, "Ashroot Animist", Zone::Battlefield),
            put(&mut state, P0, "Ashroot Animist", Zone::Battlefield),
        ];
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        pass_to_step_end(&mut state, P0, Step::BeginCombat);
        step(&mut state, Action::Pass).unwrap();
        assert!(
            matches!(advance_until_decision(&mut state), Decision::DeclareAttackers { eligible, .. }
            if attackers.iter().all(|a| eligible.contains(a)))
        );
        step(&mut state, Action::DeclareAttackers(attackers.to_vec())).unwrap();
        for _ in 0..24 {
            let action = match advance_until_decision(&mut state) {
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&Target::Object(elf)));
                    Action::ChooseTarget(Target::Object(elf))
                }
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                other => panic!("Ashroot fixture cannot finish the attack triggers: {other:?}"),
            };
            step(&mut state, action).unwrap();
        }
        let installed = |event: &CommittedEvent| {
            matches!(
                event,
                CommittedEvent::AshrootDispatchV2 {
                    journal: JournalV2::Installed { .. }
                }
            )
        };
        assert_eq!(
            state
                .engine
                .event_history
                .iter()
                .filter(|e| installed(e))
                .count(),
            2
        );
        pass_to_step_end(&mut state, P0, Step::End);
        let expired = |event: &CommittedEvent| {
            matches!(
                event,
                CommittedEvent::AshrootDispatchV2 {
                    journal: JournalV2::Expired { .. }
                }
            )
        };
        let (fit, early) = resolve_at_bound(&state, ObjectId(0), |event| {
            matches!(
                event,
                CommittedEvent::AshrootDispatchV2 {
                    journal: JournalV2::Cleanup { .. }
                }
            )
        });
        let (_, later) = resolve_at_bound(&state, ObjectId(0), expired);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| expired(e))
                .count(),
            2
        );
        assert!(!early.engine.event_history.iter().any(expired));
        assert_eq!(
            later
                .engine
                .event_history
                .iter()
                .filter(|e| expired(e))
                .count(),
            1
        );
    }

    #[test]
    fn zul_ashur_cleanup_crossings_stop_before_scanning_and_expiring_permissions() {
        let mut state = world();
        let zul = put(&mut state, P0, "Zul Ashur, Lich Lord", Zone::Battlefield);
        for _ in 0..2 {
            let zombie = put(&mut state, P0, "Soul-Shackled Zombie", Zone::Graveyard);
            activate(&mut state, zul, 0);
            before_resolution(
                &mut state,
                zul,
                StackItemKind::ActivatedAbility,
                &[Target::Object(zombie)],
            );
            step(&mut state, Action::Pass).unwrap();
            state.objects.get_mut(zul).tapped = false;
        }
        pass_to_step_end(&mut state, P0, Step::End);
        let expired =
            |event: &CommittedEvent| matches!(event, CommittedEvent::ZulAshurExpiredV1 { .. });
        let (fit, _) = resolve_at_bound(&state, ObjectId(0), |event| {
            matches!(event, CommittedEvent::ZulAshurCleanupEnteredV1 { .. })
        });
        resolve_at_bound(&state, ObjectId(0), |event| {
            matches!(event, CommittedEvent::ZulAshurCleanupV1 { .. })
        });
        resolve_at_bound(&state, ObjectId(0), expired);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| expired(e))
                .count(),
            2
        );
    }

    fn healer_at_priority(state: &mut GameState) -> ObjectId {
        let healer = put(state, P0, "Healer of the Glade", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 1;
        cast(state, healer);
        before_resolution(state, healer, StackItemKind::TriggeredAbility, &[]);
        healer
    }

    #[test]
    fn wide_conqueror_receipts_stop_capture_and_collection_loops() {
        use crate::next_five_public_v59::tests as native;
        use crate::snack_wide_life_v59::custody::JournalV59;
        let (mut state, snack, _) = crate::snack_wide_life_v59::tests::scene(P0, false);
        crate::snack_wide_life_v59::tests::gain_input(&mut state, P0);
        for _ in 0..2 {
            native::cast(&mut state, P0, "Bloodthirsty Conqueror", None, None);
            native::settle(&mut state);
        }
        crate::midnight_snack_v1::tests::activate_paid(&mut state, P0, snack);
        before_resolution(&mut state, snack, StackItemKind::ActivatedAbility, &[]);
        let input = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::ConquerorObserverInputV59 { .. })
        };
        let batch =
            |event: &CommittedEvent| matches!(event, CommittedEvent::ConquerorLossBatchV59 { .. });
        let captured =
            |event: &CommittedEvent| matches!(event, CommittedEvent::ConquerorCapturedV59 { .. });
        let collected =
            |event: &CommittedEvent| matches!(event, CommittedEvent::ConquerorCollectedV59 { .. });
        let (fit, first_input) = resolve_at_bound(&state, snack, input);
        let (_, first_batch) = resolve_at_bound(&state, snack, batch);
        let (_, first_capture) = resolve_at_bound(&state, snack, captured);
        let (_, first_collection) = resolve_at_bound(&state, snack, collected);
        assert!(first_collection.engine.pending_triggers.is_empty());
        assert_eq!(
            first_collection
                .engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            1
        );
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            2
        );
        assert!(!first_input.engine.event_log.iter().any(captured));
        assert!(!first_batch.engine.event_log.iter().any(captured));
        assert_eq!(
            first_capture
                .engine
                .event_log
                .iter()
                .filter(|e| captured(e))
                .count(),
            1
        );
        let source = next_trigger_after_pass(&mut state);
        before_resolution(&mut state, source, StackItemKind::TriggeredAbility, &[]);
        for checkpoint in 0..5 {
            resolve_at_bound(&state, source, |event| match (checkpoint, event) {
                (3, CommittedEvent::LifeGainWideV59 { player: P0, .. }) => true,
                (_, CommittedEvent::ConquerorJournalV59 { journal }) => matches!(
                    (checkpoint, journal.as_ref()),
                    (0, JournalV59::RemovalInput { .. })
                        | (1, JournalV59::Removed { .. })
                        | (2, JournalV59::GainInput { .. })
                        | (4, JournalV59::Gain { .. })
                ),
                _ => false,
            });
        }
    }

    #[test]
    fn panda_gain_crossing_stops_before_the_second_observer() {
        let mut state = world();
        let pandas = [
            put(&mut state, P0, "Fiendish Panda", Zone::Battlefield),
            put(&mut state, P0, "Fiendish Panda", Zone::Battlefield),
        ];
        let healer = healer_at_priority(&mut state);
        let capture = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::FiendishPandaLifeGainCaptureV1 { source, .. }
                if pandas.contains(&source.source))
        };
        let (fit, crossed) = resolve_at_bound(&state, healer, capture);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| capture(e))
                .count(),
            2
        );
        assert_eq!(
            crossed
                .engine
                .event_log
                .iter()
                .filter(|e| capture(e))
                .count(),
            1
        );
    }

    #[test]
    fn panda_collection_crossing_stops_before_the_second_receipt() {
        let mut state = world();
        put(&mut state, P0, "Fiendish Panda", Zone::Battlefield);
        put(&mut state, P0, "Fiendish Panda", Zone::Battlefield);
        healer_at_priority(&mut state);
        let collected = |event: &CommittedEvent| {
            matches!(
                event,
                CommittedEvent::FiendishPandaCaptureCollectedV1 { .. }
            )
        };
        let (fit, crossed) = resolve_at_bound(&state, resolving_source(&state), collected);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            2
        );
        assert_eq!(
            crossed
                .engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            1
        );
    }

    #[test]
    fn panda_counter_crossing_stops_before_the_outcome_receipt() {
        let mut state = world();
        let panda = put(&mut state, P0, "Fiendish Panda", Zone::Battlefield);
        healer_at_priority(&mut state);
        step(&mut state, Action::Pass).unwrap();
        before_resolution(&mut state, panda, StackItemKind::TriggeredAbility, &[]);
        let (fit, crossed) = resolve_at_bound(
            &state,
            panda,
            |event| matches!(event, CommittedEvent::PlusOneCountersAdded { object, .. } if *object == panda),
        );
        assert_eq!(fit.objects.get(panda).counters.plus1_plus1, 1);
        assert_eq!(crossed.objects.get(panda).counters.plus1_plus1, 1);
    }

    #[test]
    fn sower_restriction_installation_and_expiry_stop_at_crossing() {
        let mut state = world();
        let sower = put(&mut state, P0, "Sower of Chaos", Zone::Hand);
        let targets = [
            put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
            put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
        ];
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 4;
        cast(&mut state, sower);
        before_resolution(&mut state, sower, StackItemKind::Spell, &[]);
        step(&mut state, Action::Pass).unwrap();
        for target in targets {
            state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 3;
            activate(&mut state, sower, 0);
            before_resolution(
                &mut state,
                sower,
                StackItemKind::ActivatedAbility,
                &[Target::Object(target)],
            );
            let (fit, crossed) = resolve_at_bound(&state, sower, |event| {
                matches!(event, CommittedEvent::SowerRestrictionInstalledV1 { .. })
            });
            assert!(crate::sower_of_chaos_v1::cant_block(&fit, target));
            assert!(!crate::sower_of_chaos_v1::cant_block(&crossed, target));
            step(&mut state, Action::Pass).unwrap();
            advance_until_decision(&mut state);
        }
        pass_to_step_end(&mut state, P0, Step::End);
        let expired = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::SowerRestrictionExpiredV1 { .. })
        };
        let (fit, crossed) = resolve_at_bound(&state, ObjectId(0), expired);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| expired(e))
                .count(),
            2
        );
        assert_eq!(
            crossed
                .engine
                .event_history
                .iter()
                .filter(|e| expired(e))
                .count(),
            1
        );
    }

    #[test]
    fn faebloom_token_crossing_stops_before_reflexive_capture() {
        let mut state = world();
        let trick = put(&mut state, P0, "Faebloom Trick", Zone::Hand);
        let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 3;
        cast(&mut state, trick);
        before_resolution(&mut state, trick, StackItemKind::Spell, &[]);
        let token = crate::faebloom_trick_v43::token_definition().unwrap();
        let mut pilot = state.clone();
        answer_and_advance(&mut pilot, Action::Pass);
        let start = state.engine.event_history.len();
        let created = pilot
            .engine
            .event_history
            .range_v2(start..)
            .iter()
            .filter_map(|event| match event {
                CommittedEvent::CreateToken {
                    object, token_def, ..
                } if *token_def == token => Some(*object),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(created.len(), 2);
        let captured = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::FaebloomJournalV43 { journal }
                    if matches!(journal.as_ref(), crate::faebloom_trick_v43::JournalV43::ReflexiveCaptured { .. }))
        };
        for (index, &created_id) in created.iter().enumerate() {
            let (fit, crossed) = resolve_at_bound(
                &state,
                trick,
                |event| matches!(event, CommittedEvent::CreateToken { object, .. } if *object == created_id),
            );
            assert!(fit
                .engine
                .event_history
                .range_v2(start..)
                .iter()
                .any(captured));
            assert!(!crossed
                .engine
                .event_history
                .range_v2(start..)
                .iter()
                .any(captured));
            assert_eq!(
                crossed
                    .engine
                    .event_history
                    .range_v2(start..)
                    .iter()
                    .filter(|e| matches!(e, CommittedEvent::CreateToken { .. }))
                    .count(),
                index + 1
            );
        }
        resolve_at_bound(&state, trick, captured);
        resolve_at_bound(&state, trick, |event| {
            matches!(event, CommittedEvent::FaebloomJournalV43 { journal }
                if matches!(journal.as_ref(), crate::faebloom_trick_v43::JournalV43::Collected { .. }))
        });
        resolve_at_bound(&state, trick, |event| {
            matches!(event, CommittedEvent::FaebloomJournalV43 { journal }
                if matches!(journal.as_ref(), crate::faebloom_trick_v43::JournalV43::RemovalInput { .. }))
        });
        resolve_at_bound(&state, trick, |event| {
            matches!(event, CommittedEvent::FaebloomJournalV43 { journal }
                if matches!(journal.as_ref(), crate::faebloom_trick_v43::JournalV43::Created { .. }))
        });
        step(&mut state, Action::Pass).unwrap();
        before_resolution(
            &mut state,
            trick,
            StackItemKind::TriggeredAbility,
            &[Target::Object(elf)],
        );
        resolve_at_bound(
            &state,
            trick,
            |event| matches!(event, CommittedEvent::Tap { object } if *object == elf),
        );
    }

    fn fake_death_ready() -> (GameState, [ObjectId; 2]) {
        let mut state = world();
        let elves = [
            put(&mut state, P0, "Llanowar Elves", Zone::Battlefield),
            put(&mut state, P0, "Llanowar Elves", Zone::Battlefield),
        ];
        for elf in elves {
            let fake = put(&mut state, P0, "Fake Your Own Death", Zone::Hand);
            state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 2;
            cast(&mut state, fake);
            before_resolution(
                &mut state,
                fake,
                StackItemKind::Spell,
                &[Target::Object(elf)],
            );
            step(&mut state, Action::Pass).unwrap();
        }
        let day = put(&mut state, P0, "Day of Judgment", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 4;
        cast(&mut state, day);
        before_resolution(&mut state, day, StackItemKind::Spell, &[]);
        (state, elves)
    }

    #[test]
    fn fake_death_collection_crossings_stop_before_later_receipts_and_publication() {
        let (state, elves) = fake_death_ready();
        let is_input = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::FakeJournalV50 { journal }
                if matches!(journal.as_ref(), JournalV50::CollectionInput { captures } if captures.len() == elves.len()))
        };
        let is_collected = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::FakeJournalV50 { journal }
                if matches!(journal.as_ref(), JournalV50::DeathCollected { .. }))
        };
        let (fit, _) = resolve_at_bound(&state, resolving_source(&state), is_input);
        resolve_at_bound(&state, resolving_source(&state), is_collected);
        resolve_at_bound(&state, resolving_source(&state), |event| {
            matches!(event, CommittedEvent::FakeJournalV50 { journal }
                if matches!(journal.as_ref(), JournalV50::CollectionCompleted { .. }))
        });
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| is_collected(e))
                .count(),
            2
        );
    }

    #[test]
    fn fake_death_resolution_crossings_stop_before_return_and_treasure_programs() {
        let (mut state, elves) = fake_death_ready();
        let source = next_trigger_after_pass(&mut state);
        assert!(elves.contains(&source));
        before_resolution(&mut state, source, StackItemKind::TriggeredAbility, &[]);
        let (fit, input_crossed) = resolve_at_bound(&state, source, |event| {
            matches!(event, CommittedEvent::FakeJournalV50 { journal }
                if matches!(journal.as_ref(), JournalV50::DeathResolutionInput { .. }))
        });
        let (_, treasure_crossed) = resolve_at_bound(&state, source, |event| {
            matches!(event, CommittedEvent::FakeJournalV50 { journal }
                if matches!(journal.as_ref(), JournalV50::DeathTreasureInput { .. }))
        });
        let treasures = |state: &GameState| {
            state.players[P0.index()]
                .battlefield
                .iter()
                .filter(|&&object| state.objects.get(object).name == "Treasure Token")
                .count()
        };
        assert_eq!(fit.objects.get(source).zone, Zone::Battlefield);
        assert_eq!(input_crossed.objects.get(source).zone, Zone::Graveyard);
        assert_eq!(treasure_crossed.objects.get(source).zone, Zone::Battlefield);
        assert_eq!(treasures(&fit), 1);
        assert_eq!(treasures(&input_crossed), 0);
        assert_eq!(treasures(&treasure_crossed), 0);
    }

    fn owned_trigger_at_bound(
        state: &GameState,
        source: ObjectId,
        receipt: impl Fn(&CommittedEvent) -> bool,
    ) -> (GameState, GameState) {
        use crate::step_bound_v1::{late_charges_v1, late_reads_v1};
        // The resolution scope restores a bound halt even after a spurious
        // InvalidEffectContinuation. Check its progress before the next advance.
        let run = |branch: &mut GameState| {
            late_charges_v1::take_crossings();
            late_reads_v1::take();
            let progress = resolve_top_of_stack(branch);
            (
                progress,
                late_charges_v1::take_crossings(),
                late_reads_v1::take(),
            )
        };
        let ((fit, completed), (crossed, stopped)) = at_bound(state, source, run, receipt);
        assert_eq!(completed, (ResolutionProgress::Complete, 0, vec![]));
        assert_eq!(stopped, (ResolutionProgress::Complete, 1, vec![]));
        assert_eq!(
            crossed.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, source))
        );
        assert_eq!(
            crossed.engine.event_history.step_budget_v1().halt_source,
            Some(source)
        );
        (fit, crossed)
    }

    #[test]
    fn fake_death_return_and_treasure_crossings_preserve_the_resolving_source() {
        let (mut state, elves) = fake_death_ready();
        let source = next_trigger_after_pass(&mut state);
        assert!(elves.contains(&source));
        before_resolution(&mut state, source, StackItemKind::TriggeredAbility, &[]);
        let (fit, returned) = owned_trigger_at_bound(
            &state,
            source,
            zone_receipt(source, Zone::Graveyard, Zone::Battlefield),
        );
        let (_, created) = owned_trigger_at_bound(&state, source, |event| {
            matches!(event, CommittedEvent::CreateToken { controller: P0, .. })
        });
        assert_eq!(returned.objects.get(source).zone, Zone::Battlefield);
        assert_eq!(returned.players[P0.index()].battlefield, vec![source]);
        assert_eq!(
            created.players[P0.index()].battlefield,
            fit.players[P0.index()].battlefield
        );
        assert_eq!(fit.players[P0.index()].battlefield.len(), 2);
        assert_ne!(returned.stack.last().unwrap().source, source);
    }

    #[test]
    fn fake_death_aura_completion_stops_before_the_replacement_scan() {
        use crate::step_bound_v1::{late_charges_v1, late_reads_v1};

        let mut state = world();
        let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let aura = put(&mut state, P0, "Witness Protection", Zone::Battlefield);
        state
            .attach_object_exact(
                aura,
                state.objects.get(aura).zone_change_count,
                host,
                state.objects.get(host).zone_change_count,
            )
            .unwrap();
        // Use the existing animated Aura fixture, then actually pay for Fake.
        let timestamp = next_timestamp(&mut state);
        state.objects.get_mut(aura).v4.creature_upgrade =
            Some(crate::standard_creatures_v1::CreatureUpgradeV1 {
                temporary_creature: Some((4, 4, timestamp)),
                ..Default::default()
            });
        let fake = put(&mut state, P0, "Fake Your Own Death", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 2;
        cast(&mut state, fake);
        before_resolution(
            &mut state,
            fake,
            StackItemKind::Spell,
            &[Target::Object(aura)],
        );
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::CastSpellOrPass { .. }
        ));
        crate::event::propose_and_commit(
            &mut state,
            crate::event::ProposedEvent::zone_change(aura, Zone::Graveyard),
        );
        before_resolution(&mut state, aura, StackItemKind::TriggeredAbility, &[]);

        // Let the real driver own the linked Aura operation and select the only host.
        let run = |branch: &mut GameState| {
            late_reads_v1::take();
            late_charges_v1::take_crossings();
            let decision = answer_and_advance(branch, Action::Pass);
            (
                decision,
                late_charges_v1::take_crossings(),
                late_reads_v1::take(),
            )
        };
        let ((fit, _), (crossed, stopped)) = at_bound(&state, aura, run, |event| {
            matches!(event, CommittedEvent::FakeJournalV50 { journal }
                if matches!(journal.as_ref(), JournalV50::AuraReturnCompleted { selected: Some(_), .. }))
        });
        assert_eq!(stopped, (bound_halt(aura), 1, vec![]));
        assert_eq!(crossed.objects.get(aura).zone, Zone::Battlefield);
        assert!(crossed.objects.get(aura).tapped);
        assert_eq!(crossed.players[P0.index()].battlefield.len(), 2);
        assert_eq!(fit.players[P0.index()].battlefield.len(), 3);
    }

    #[test]
    fn paid_panda_crossings_stop_before_the_next_clone_or_journal_row() {
        use crate::fiendish_panda_v1::custody::JournalV1;

        let mut state = world();
        let panda = put(&mut state, P0, "Fiendish Panda", Zone::Hand);
        for (color, amount) in [(ManaColor::W, 1), (ManaColor::B, 1), (ManaColor::C, 2)] {
            state.players[P0.index()].mana_pool[color.pool_index()] = amount;
        }
        cast(&mut state, panda);
        before_resolution(&mut state, panda, StackItemKind::Spell, &[]);
        step(&mut state, Action::Pass).unwrap();
        healer_at_priority(&mut state);
        assert_eq!(next_trigger_after_pass(&mut state), panda);
        before_resolution(&mut state, panda, StackItemKind::TriggeredAbility, &[]);
        for checkpoint in 0..6 {
            let (fit, crossed) = owned_trigger_at_bound(&state, panda, |event| match event {
                CommittedEvent::FiendishPandaJournalV1 { journal } => matches!(
                    (checkpoint, journal.as_ref()),
                    (0, JournalV1::RemovalInput { .. })
                        | (1, JournalV1::Removed { .. })
                        | (2, JournalV1::OperationInput { .. })
                        | (4, JournalV1::Operation { .. })
                        | (5, JournalV1::Closed { .. })
                ),
                CommittedEvent::PlusOneCountersAdded { object, .. } => {
                    checkpoint == 3 && *object == panda
                }
                _ => false,
            });
            assert_eq!(fit.objects.get(panda).counters.plus1_plus1, 1);
            assert_eq!(
                crossed.objects.get(panda).counters.plus1_plus1,
                if checkpoint < 3 { 0 } else { 1 }
            );
            assert!(crossed.stack.is_empty());
        }
    }

    #[test]
    fn soul_shackled_zombie_stops_between_exiles_and_between_life_events() {
        let mut state = world();
        let zombie = put(&mut state, P0, "Soul-Shackled Zombie", Zone::Hand);
        let cards = [
            put(&mut state, P1, "Llanowar Elves", Zone::Graveyard),
            put(&mut state, P1, "Forest", Zone::Graveyard),
        ];
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 4;
        cast(&mut state, zombie);
        before_resolution(
            &mut state,
            zombie,
            StackItemKind::TriggeredAbility,
            &cards.map(Target::Object),
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            zombie,
            zone_receipt(cards[0], Zone::Graveyard, Zone::Exile),
        );
        assert_eq!(fit.objects.get(cards[1]).zone, Zone::Exile);
        assert_eq!(crossed.objects.get(cards[1]).zone, Zone::Graveyard);
        let ((_, _), (crossed, _)) = at_bound(
            &state,
            zombie,
            |state| {
                crate::step_bound_v1::deferred_sites_v1::take();
                answer_and_advance(state, Action::Pass)
            },
            |event| {
                matches!(
                    event,
                    CommittedEvent::LifeLoss {
                        player: P1,
                        amount: 2
                    }
                )
            },
        );
        assert_eq!(
            fit.players[P0.index()].life,
            state.players[P0.index()].life + 2
        );
        assert_eq!(
            crossed.players[P0.index()].life,
            state.players[P0.index()].life
        );
        assert!(!crate::step_bound_v1::deferred_sites_v1::take()
            .iter()
            .any(|site| site.contains("soul_shackled_zombie_v1.rs")));
    }

    #[test]
    fn authority_collection_crossing_stops_before_the_second_receipt() {
        let mut state = world();
        put(
            &mut state,
            P1,
            "Authority of the Consuls",
            Zone::Battlefield,
        );
        put(
            &mut state,
            P1,
            "Authority of the Consuls",
            Zone::Battlefield,
        );
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 1;
        cast(&mut state, elf);
        before_resolution(&mut state, elf, StackItemKind::Spell, &[]);
        let collected = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::AuthorityEntryCollectedV1 { .. })
        };
        let (fit, crossed) = resolve_at_bound(&state, resolving_source(&state), collected);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            2
        );
        assert_eq!(
            crossed
                .engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            1
        );
        let authority = next_trigger_after_pass(&mut state);
        before_resolution(&mut state, authority, StackItemKind::TriggeredAbility, &[]);
        resolve_at_bound(&state, authority, |event| {
            matches!(
                event,
                CommittedEvent::LifeGain {
                    player: P1,
                    amount: 1
                }
            )
        });
    }

    // Counter a genuinely published trigger by its stack identity. Other
    // triggers with the same source must survive removal of the top one.
    fn counter_trigger_at_bound(
        state: &GameState,
        receipt: impl Fn(&CommittedEvent) -> bool,
    ) -> (GameState, GameState) {
        let item = state.stack.last().unwrap();
        assert_eq!(item.kind, StackItemKind::TriggeredAbility);
        let ((fit, removed), (crossed, stopped)) = at_bound(
            state,
            item.source,
            |branch| match counter_stack_item_by_id(branch, item.v4.stack_item_id) {
                Ok(removed) => removed,
                Err(crate::step_bound_v1::StopV1::Crossed(crossing)) => {
                    crossing.settle_at(branch, item.source);
                    None
                }
                Err(other) => panic!("unexpected counter refusal {other:?}"),
            },
            receipt,
        );
        assert_eq!(removed.as_ref(), Some(item));
        assert!(stopped.is_none());
        for branch in [&fit, &crossed] {
            assert_eq!(
                branch.stack.as_slice(),
                &state.stack[..state.stack.len() - 1]
            );
        }
        (fit, crossed)
    }

    #[test]
    fn arahbo_collection_crossing_stops_before_the_second_receipt() {
        let mut state = world();
        put(&mut state, P0, "Arahbo, the First Fang", Zone::Battlefield);
        for _ in 0..2 {
            put(&mut state, P0, "Savannah Lions", Zone::Graveyard);
        }
        let raise = put(&mut state, P0, "Raise the Past", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 2;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        cast(&mut state, raise);
        before_resolution(&mut state, raise, StackItemKind::Spell, &[]);
        let (fit, _) = resolve_at_bound(&state, resolving_source(&state), |event| {
            matches!(event, CommittedEvent::ArahboTokenCollectedV1 { .. })
        });
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| matches!(e, CommittedEvent::ArahboTokenCollectedV1 { .. }))
                .count(),
            2
        );
        let arahbo = next_trigger_after_pass(&mut state);
        before_resolution(&mut state, arahbo, StackItemKind::TriggeredAbility, &[]);
        for cut in 0..3 {
            let (fit, crossed) = counter_trigger_at_bound(&state, |e| match cut {
                0 => matches!(e, CommittedEvent::ArahboCounterInputV1 { .. }),
                1 => matches!(e, CommittedEvent::ArahboTokenRemovedV1 { .. }),
                _ => matches!(
                    e,
                    CommittedEvent::ArahboTokenCompletedV1 {
                        token_history_index: None,
                        ..
                    }
                ),
            });
            for branch in [&fit, &crossed] {
                assert_eq!(branch.players[0].battlefield, state.players[0].battlefield);
            }
        }
        resolve_at_bound(&state, arahbo, |event| {
            matches!(event, CommittedEvent::ArahboTokenRemovedV1 { .. })
        });
        let cat = card_def::card_id_by_name("Cat Token").unwrap();
        resolve_at_bound(
            &state,
            arahbo,
            |event| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == cat),
        );
    }

    fn terror_before_two_uprisings() -> GameState {
        let mut state = world();
        for _ in 0..2 {
            put(&mut state, P0, "Garruk's Uprising", Zone::Battlefield);
        }
        let terror = put(&mut state, P0, "Tolarian Terror", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 6;
        cast(&mut state, terror);
        before_resolution(&mut state, terror, StackItemKind::Spell, &[]);
        state
    }

    #[test]
    fn garruks_uprising_collection_crossing_stops_before_the_second_receipt() {
        let state = terror_before_two_uprisings();
        let (fit, _) = resolve_at_bound(&state, resolving_source(&state), |event| {
            matches!(event, CommittedEvent::GarrukDrawCollectedV1 { .. })
        });
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| matches!(e, CommittedEvent::GarrukDrawCollectedV1 { .. }))
                .count(),
            2
        );
    }

    #[test]
    fn garruks_uprising_stops_at_removal_draw_or_completion() {
        let mut state = terror_before_two_uprisings();
        let source = next_trigger_after_pass(&mut state);
        before_resolution(&mut state, source, StackItemKind::TriggeredAbility, &[]);
        assert_eq!(state.stack.len(), 2);
        let hand = &state.players[0].hand;
        for cut in 0..3 {
            let (fit, crossed) = owned_trigger_at_bound(&state, source, |e| match cut {
                0 => matches!(e, CommittedEvent::GarrukDrawRemovedV1 { .. }),
                1 => matches!(e, CommittedEvent::Draw { player: P0, .. }),
                _ => matches!(
                    e,
                    CommittedEvent::GarrukDrawCompletedV1 {
                        draw_history_index: Some(_),
                        ..
                    }
                ),
            });
            assert_eq!(fit.players[0].hand.len(), hand.len() + 1);
            assert_eq!(
                crossed.players[0].hand.len(),
                hand.len() + usize::from(cut > 0)
            );
            assert_eq!(crossed.stack.as_slice(), &state.stack[..1]);
        }
        for removed in [true, false] {
            let (fit, crossed) = counter_trigger_at_bound(&state, |e| {
                if removed {
                    matches!(e, CommittedEvent::GarrukDrawRemovedV1 { .. })
                } else {
                    matches!(
                        e,
                        CommittedEvent::GarrukDrawCompletedV1 {
                            draw_history_index: None,
                            ..
                        }
                    )
                }
            });
            assert_eq!(&fit.players[0].hand, hand);
            assert_eq!(&crossed.players[0].hand, hand);
        }
    }

    #[test]
    fn leyline_axe_crossing_stops_before_opening_checkpoint_update() {
        let axe = card_def::card_id_by_name("Leyline Axe").unwrap();
        let island = card_def::card_id_by_name("Island").unwrap();
        let mut left = vec![island; 40];
        left[..7].fill(axe);
        let mut state =
            GameState::new_from_libraries(&left, &[island; 40], crate::rl::card_name, 17);
        for _ in 0..7 {
            for player in [P0, P1] {
                event::propose_and_commit(&mut state, ProposedEvent::draw(player));
            }
        }
        let Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        } = advance_until_decision(&mut state)
        else {
            panic!("the fixture must issue the Leyline Axe offer");
        };
        let checkpoint = state.leyline_opening_v1;
        let move_receipt = zone_receipt(source, Zone::Hand, Zone::Battlefield);
        let answer_receipt = |event: &CommittedEvent| {
            matches!(
                event,
                CommittedEvent::LeylineOpeningV1 {
                    record: crate::leyline_axe_v1::RecordV1::Answer { accept: true, .. }
                }
            )
        };
        for receipt in [
            &move_receipt as &dyn Fn(&CommittedEvent) -> bool,
            &answer_receipt,
        ] {
            let ((fit, _), (crossed, _)) = at_bound(
                &state,
                source,
                |state| answer_and_advance(state, Action::ChooseEffectOption(1)),
                receipt,
            );
            assert_eq!(fit.objects.get(source).zone, Zone::Battlefield);
            assert_ne!(fit.leyline_opening_v1, checkpoint);
            assert_eq!(crossed.objects.get(source).zone, Zone::Battlefield);
            assert_eq!(crossed.leyline_opening_v1, checkpoint);
        }
    }

    fn equip_pole(state: &mut GameState, pole: ObjectId, host: ObjectId) {
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        cast(state, pole);
        before_resolution(state, pole, StackItemKind::Spell, &[]);
        step(state, Action::Pass).unwrap();
        activate(state, pole, 0);
        before_resolution(
            state,
            pole,
            StackItemKind::ActivatedAbility,
            &[Target::Object(host)],
        );
        step(state, Action::Pass).unwrap();
        assert!(matches!(
            advance_until_decision(state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.objects.get(pole).v4.attached_to.unwrap().object, host);
    }

    #[test]
    fn cerberus_untap_crossing_stops_before_recording_the_trigger_result() {
        let mut state = world();
        let host = put(&mut state, P0, "Slumbering Cerberus", Zone::Battlefield);
        let pole = put(&mut state, P0, "Fishing Pole", Zone::Hand);
        equip_pole(&mut state, pole, host);
        let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(elf, Zone::Graveyard));
        event::propose_and_commit(&mut state, ProposedEvent::tap(host));
        pass_to_step_end(&mut state, P0, Step::Main2);
        step(&mut state, Action::Pass).unwrap();
        before_resolution(&mut state, host, StackItemKind::TriggeredAbility, &[]);
        let (fit, crossed) = resolve_at_bound(&state, host, |event| {
            matches!(event, CommittedEvent::FishingPoleJournalV39 { journal }
                if matches!(journal.as_ref(), JournalV39::Untapped { host: original, .. } if original.source == host))
        });
        assert!(!fit.objects.get(host).tapped);
        assert!(!crossed.objects.get(host).tapped);
        let completed = |world: &GameState| {
            world.engine.event_history
            .range_v2(state.engine.event_history.len()..).iter().any(|event|
                matches!(event, CommittedEvent::CerberusOperationV1 { source, .. } if source.source == host)
            )
        };
        assert!(completed(&fit));
        assert!(!completed(&crossed));
    }

    fn tapped_creature_with_fishing_poles() -> (GameState, ObjectId, [ObjectId; 2]) {
        let mut state = world();
        let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let poles = [
            put(&mut state, P0, "Fishing Pole", Zone::Hand),
            put(&mut state, P0, "Fishing Pole", Zone::Hand),
        ];
        for pole in poles {
            equip_pole(&mut state, pole, host);
        }
        issue_and_step_for_test(&mut state, Action::ActivateManaAbility(host)).unwrap();
        (state, host, poles)
    }

    #[test]
    fn fomo_untap_crossing_stops_before_granting_extra_combat() {
        use crate::eternal_cards_v1::EternalOpV1;
        use crate::eternal_cube_c9a_v1::C9aOpV1;
        use crate::standard_cards_v1::StandardOpV1;

        // The two printings live in separate catalogs. Use a paid Pole as the
        // source contract for the real attack effect in the FDN fixture.
        let (mut state, host, poles) = tapped_creature_with_fishing_poles();
        for name in [
            "Island",
            "Llanowar Elves",
            "Fishing Pole",
            "Banishing Light",
        ] {
            put(&mut state, P0, name, Zone::Graveyard);
        }
        assert!(crate::eternal_cards_v1::controller_has_delirium(P0, &state));
        let source = poles[0];
        let target = Target::Object(host);
        let mut ctx = ExecCtx::no_targets(source, P0);
        ctx.ability_source_contract = Some(AbilitySourceContractV4::capture(&state, source));
        ctx.targets.push(target);
        ctx.target_contracts
            .push(StackTargetContractV4::capture(&state, target));
        let op = EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::C9aV1(
            C9aOpV1::FomoAttackTriggerV1,
        )));
        let combats = |state: &GameState| {
            state
                .eternal_v1
                .as_ref()
                .map_or(0, |e| e.c9a.extra_combat_phases)
        };
        assert_eq!(combats(&state), 0);
        for capture in [None, Some(poles[0]), Some(poles[1])] {
            let ((fit, completed), (crossed, stopped)) = at_bound(
                &state,
                source,
                |state| effect::try_execute_v1(&op, &ctx, state),
                |event| match event {
                    CommittedEvent::FishingPoleJournalV39 { journal } => match journal.as_ref() {
                        JournalV39::Untapped { host: original, .. } => {
                            capture.is_none() && original.source == host
                        }
                        JournalV39::Captured { pole, .. } => capture == Some(pole.source),
                        _ => false,
                    },
                    _ => false,
                },
            );
            completed.unwrap();
            assert!(stopped.is_err());
            assert!(!fit.objects.get(host).tapped);
            assert!(!crossed.objects.get(host).tapped);
            assert_eq!(combats(&fit), 1);
            assert_eq!(combats(&crossed), 0);
        }

        // An uncrossed stun replacement still allows the additional combat.
        state.objects.get_mut(host).counters.stun = 1;
        effect::try_execute_v1(&op, &ctx, &mut state).unwrap();
        assert!(state.objects.get(host).tapped);
        assert_eq!(state.objects.get(host).counters.stun, 0);
        assert_eq!(combats(&state), 1);
    }

    #[test]
    fn legolas_untap_crossing_stops_before_granting_reflexes() {
        // The two cards live in separate catalogs. Drive the real effect
        // directly against a metered untap, without adding a card to FDN.
        let (state, host, poles) = tapped_creature_with_fishing_poles();
        let source = poles[0];
        let mut ctx = ExecCtx::no_targets(source, P0);
        let target = Target::Object(host);
        ctx.targets.push(target);
        ctx.target_contracts
            .push(StackTargetContractV4::capture(&state, target));
        let op = crate::eternal_legacy_e9a_v1::legolas_quick_reflexes();
        let ((fit, completed), (crossed, stopped)) = at_bound(
            &state,
            source,
            |state| effect::try_execute_v1(&op, &ctx, state),
            |event| {
                matches!(event, CommittedEvent::FishingPoleJournalV39 { journal }
                if matches!(journal.as_ref(), JournalV39::Untapped { host: source, .. }
                    if source.source == host))
            },
        );
        completed.unwrap();
        assert!(stopped.is_err());
        assert!(!fit.objects.get(host).tapped);
        assert!(!crossed.objects.get(host).tapped);
        for keyword in [Keywords::REACH, Keywords::HEXPROOF] {
            assert!(has_effective_keyword(&fit, host, keyword));
            assert!(!has_effective_keyword(&crossed, host, keyword));
        }
        assert_eq!(
            crate::eternal_legacy_e9a_v1::read_state(&fit)
                .unwrap()
                .reflexes
                .len(),
            1
        );
        assert!(crate::eternal_legacy_e9a_v1::read_state(&crossed)
            .is_none_or(|e9a| e9a.reflexes.is_empty()));
    }

    #[test]
    fn fishing_pole_crossing_stops_before_later_capture_dispatch() {
        let (mut state, host, poles) = tapped_creature_with_fishing_poles();
        pass_to_step_end(&mut state, P1, Step::End);
        let capture = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::FishingPoleJournalV39 { journal }
                if matches!(journal.as_ref(), JournalV39::Captured { pole, .. }
                    if poles.contains(&pole.source)))
        };
        let (fit, authority_crossed) = resolve_at_bound(&state, host, |event| {
            matches!(event, CommittedEvent::FishingPoleJournalV39 { journal }
                if matches!(journal.as_ref(), JournalV39::Untapped { host: source, .. }
                    if source.source == host))
        });
        let (_, capture_crossed) = resolve_at_bound(&state, host, capture);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| capture(e))
                .count(),
            2
        );
        assert!(!authority_crossed.engine.event_log.iter().any(capture));
        assert_eq!(
            capture_crossed
                .engine
                .event_log
                .iter()
                .filter(|e| capture(e))
                .count(),
            1
        );
    }

    #[test]
    fn fishing_pole_collection_crossing_stops_before_later_collections() {
        let mut state = world();
        let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        for _ in 0..2 {
            let pole = put(&mut state, P0, "Fishing Pole", Zone::Hand);
            state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
            cast(&mut state, pole);
            before_resolution(&mut state, pole, StackItemKind::Spell, &[]);
            step(&mut state, Action::Pass).unwrap();
            activate(&mut state, pole, 0);
            before_resolution(
                &mut state,
                pole,
                StackItemKind::ActivatedAbility,
                &[Target::Object(host)],
            );
            step(&mut state, Action::Pass).unwrap();
            advance_until_decision(&mut state);
        }
        issue_and_step_for_test(&mut state, Action::ActivateManaAbility(host)).unwrap();
        pass_to_step_end(&mut state, P1, Step::End);
        let collected = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::FishingPoleJournalV39 { journal }
                if matches!(journal.as_ref(), JournalV39::Collected { .. }))
        };
        let (fit, _) = resolve_at_bound(&state, ObjectId(0), collected);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            2
        );
    }

    #[test]
    fn cerberus_end_step_crossings_stop_capture_and_collection_loops() {
        let mut state = world();
        for _ in 0..2 {
            put(&mut state, P0, "Slumbering Cerberus", Zone::Battlefield);
        }
        let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(elf, Zone::Graveyard));
        pass_to_step_end(&mut state, P0, Step::Main2);
        let observers =
            |event: &CommittedEvent| matches!(event, CommittedEvent::CerberusObserversV1 { .. });
        let capture =
            |event: &CommittedEvent| matches!(event, CommittedEvent::CerberusCaptureV1 { .. });
        let collected =
            |event: &CommittedEvent| matches!(event, CommittedEvent::CerberusCollectedV1 { .. });
        let (fit, before_capture) = resolve_at_bound(&state, ObjectId(0), observers);
        let (_, first_capture) = resolve_at_bound(&state, ObjectId(0), capture);
        resolve_at_bound(&state, ObjectId(0), collected);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            2
        );
        assert!(!before_capture.engine.event_log.iter().any(capture));
        assert_eq!(
            first_capture
                .engine
                .event_log
                .iter()
                .filter(|e| capture(e))
                .count(),
            1
        );
    }

    #[test]
    fn stromkirk_trigger_stops_at_removal_counter_operation_or_completion() {
        let mut state = world();
        let thief = put(&mut state, P0, "Stromkirk Bloodthief", Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::life_loss(P1, 1));
        pass_to_step_end(&mut state, P0, Step::Main2);
        step(&mut state, Action::Pass).unwrap();
        before_resolution(
            &mut state,
            thief,
            StackItemKind::TriggeredAbility,
            &[Target::Object(thief)],
        );
        for cut in 0..4 {
            let (fit, crossed) = owned_trigger_at_bound(&state, thief, |e| match cut {
                0 => matches!(e, CommittedEvent::StromkirkResolutionRemovedV2 { .. }),
                1 => {
                    matches!(e, CommittedEvent::PlusOneCountersAdded { object, .. } if *object == thief)
                }
                2 => matches!(e, CommittedEvent::StromkirkOperationV2 { .. }),
                _ => matches!(e, CommittedEvent::StromkirkCompletedV2 { .. }),
            });
            assert_eq!(fit.objects.get(thief).counters.plus1_plus1, 1);
            assert_eq!(
                crossed.objects.get(thief).counters.plus1_plus1,
                i32::from(cut > 0)
            );
        }
        for cut in 0..3 {
            let (fit, crossed) = counter_trigger_at_bound(&state, |e| match cut {
                0 => matches!(e, CommittedEvent::StromkirkCounterRemovedV2 { .. }),
                1 => matches!(e, CommittedEvent::StromkirkOperationV2 { .. }),
                _ => matches!(e, CommittedEvent::StromkirkCompletedV2 { .. }),
            });
            for branch in [&fit, &crossed] {
                assert_eq!(branch.objects.get(thief).counters.plus1_plus1, 0);
            }
        }
    }

    #[test]
    fn stromkirk_end_step_crossings_stop_capture_and_collection_loops() {
        let mut state = world();
        for _ in 0..2 {
            put(&mut state, P0, "Stromkirk Bloodthief", Zone::Battlefield);
        }
        event::propose_and_commit(&mut state, ProposedEvent::life_loss(P1, 1));
        pass_to_step_end(&mut state, P0, Step::Main2);
        let observers = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::StromkirkEndStepObserversV1 { .. })
        };
        let capture = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::StromkirkTriggerCaptureV2 { .. })
        };
        let collected =
            |event: &CommittedEvent| matches!(event, CommittedEvent::StromkirkCollectedV2 { .. });
        let (fit, before_capture) = resolve_at_bound(&state, ObjectId(0), observers);
        let (_, first_capture) = resolve_at_bound(&state, ObjectId(0), capture);
        resolve_at_bound(&state, ObjectId(0), collected);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            2
        );
        assert!(!before_capture.engine.event_log.iter().any(capture));
        assert_eq!(
            first_capture
                .engine
                .event_log
                .iter()
                .filter(|e| capture(e))
                .count(),
            1
        );
    }

    #[test]
    fn hunter_collection_crossing_stops_before_the_second_attacker() {
        let mut state = world();
        let attackers = [
            put(&mut state, P0, "High-Society Hunter", Zone::Battlefield),
            put(&mut state, P0, "High-Society Hunter", Zone::Battlefield),
        ];
        pass_to_step_end(&mut state, P0, Step::BeginCombat);
        step(&mut state, Action::Pass).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::DeclareAttackers { player: P0, eligible }
                if attackers.iter().all(|attacker| eligible.contains(attacker))
        ));
        let is_collection = |event: &CommittedEvent| {
            matches!(
                event,
                CommittedEvent::HighSocietyHunterAttackCollectedV1 { .. }
            )
        };
        let ((fit, _), (crossed, _)) = at_bound(
            &state,
            attackers[0],
            |state| answer_and_advance(state, Action::DeclareAttackers(attackers.to_vec())),
            is_collection,
        );
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| is_collection(e))
                .count(),
            2
        );
        assert_eq!(
            crossed
                .engine
                .event_history
                .iter()
                .filter(|e| is_collection(e))
                .count(),
            1
        );
    }

    #[test]
    fn conqueror_collection_crossing_stops_before_the_second_observer() {
        use crate::bloodthirsty_conqueror_v49::custody::JournalV49;
        let mut state = world();
        for _ in 0..2 {
            put(&mut state, P0, "Bloodthirsty Conqueror", Zone::Battlefield);
        }
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, bolt);
        before_resolution(
            &mut state,
            bolt,
            StackItemKind::Spell,
            &[Target::Player(P1)],
        );
        let collected =
            |event: &CommittedEvent| matches!(event, CommittedEvent::ConquerorCollectedV49 { .. });
        let (fit, _) = resolve_at_bound(&state, resolving_source(&state), collected);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| collected(e))
                .count(),
            2
        );
        let source = next_trigger_after_pass(&mut state);
        before_resolution(&mut state, source, StackItemKind::TriggeredAbility, &[]);
        for checkpoint in 0..5 {
            resolve_at_bound(&state, source, |event| match (checkpoint, event) {
                (
                    3,
                    CommittedEvent::LifeGain {
                        player: P0,
                        amount: 3,
                    },
                ) => true,
                (_, CommittedEvent::ConquerorJournalV49 { journal }) => matches!(
                    (checkpoint, journal.as_ref()),
                    (0, JournalV49::RemovalInput { .. })
                        | (1, JournalV49::Removed { .. })
                        | (2, JournalV49::GainInput { .. })
                        | (4, JournalV49::Gain { .. })
                ),
                _ => false,
            });
        }
    }
}

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 8], &[island; 8], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

fn answer_and_advance(state: &mut GameState, action: Action) -> Decision {
    step(state, action).unwrap();
    advance_until_decision_in_driver_v1(state)
}

fn bound_halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source,
    }
}

fn cast(state: &mut GameState, spell: ObjectId) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&spell)
    ));
    step(state, Action::CastSpell(spell)).unwrap();
}

fn activate(state: &mut GameState, source: ObjectId, index: u8) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { activatable_abilities, .. }
            if activatable_abilities.contains(&(source, index))
    ));
    step(state, Action::ActivateAbility(source, index)).unwrap();
}

fn pass_to_step_end(state: &mut GameState, player: PlayerId, phase: Step) {
    for _ in 0..96 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. }
                if state.active_player == player
                    && state.step == phase
                    && state.stack.is_empty()
                    && state.engine.priority_passes.contains(&true) =>
            {
                return;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            other => panic!("unexpected turn advance: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the fixture did not reach the last pass of its required step");
}

fn before_resolution(
    state: &mut GameState,
    source: ObjectId,
    kind: StackItemKind,
    targets: &[Target],
) {
    let mut targets = targets.iter().copied();
    for _ in 0..20 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => {
                if state.stack.last().is_some_and(|item| {
                    item.source == source
                        && item.kind == kind
                        && state.engine.priority_passes.contains(&true)
                }) {
                    assert!(targets.next().is_none(), "unused fixture target");
                    return;
                }
                assert!(
                    !state.stack.is_empty(),
                    "fixture item did not reach the stack"
                );
                Action::Pass
            }
            Decision::ChooseTargets {
                legal_targets,
                can_finish,
                ..
            } => {
                if let Some(target) = targets.next() {
                    assert!(legal_targets.contains(&target));
                    Action::ChooseTarget(target)
                } else {
                    assert!(can_finish);
                    Action::FinishEffectSelection
                }
            }
            Decision::ChooseEffectTargets {
                legal_targets,
                can_finish,
                ..
            } => {
                if let Some(target) = targets.next() {
                    assert!(legal_targets.contains(&target));
                    Action::ChooseEffectTarget(target)
                } else {
                    assert!(can_finish);
                    Action::FinishEffectSelection
                }
            }
            other => panic!("unexpected fixture decision: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("fixture item never reached its last priority pass");
}

fn zone_receipt(expected: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: start, to: end, .. }
            if (*object, *start, *end) == (expected, from, to))
    }
}

fn resolve_at_bound(
    state: &GameState,
    source: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let ((fit, _), (crossed, stopped)) = at_bound(
        state,
        source,
        |state| answer_and_advance(state, Action::Pass),
        receipt,
    );
    assert_eq!(stopped, bound_halt(source));
    (fit, crossed)
}

#[cfg(feature = "eternal-fixtures")]
mod eternal {
    use super::*;
    use crate::step_bound_v1::deferred_sites_v1;

    fn trace_deferrals(state: &mut GameState, action: Action) -> (Decision, Vec<String>) {
        deferred_sites_v1::take();
        let decision = answer_and_advance(state, action);
        (decision, deferred_sites_v1::take())
    }

    #[test]
    fn pauper_dispatch_stops_at_tap_before_metalcraft_exile() {
        let mut state = world();
        for _ in 0..3 {
            put(&mut state, P0, "Ancient Den", Zone::Battlefield);
        }
        let target = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
        let spell = put(&mut state, P0, "Dispatch", Zone::Hand);
        state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Object(target)],
        );
        let ((fit, _), (crossed, (halt, deferred))) = at_bound(
            &state,
            spell,
            |s| trace_deferrals(s, Action::Pass),
            |ev| matches!(ev, CommittedEvent::Tap { object } if *object == target),
        );
        assert_eq!(halt, bound_halt(spell));
        assert_eq!(fit.objects.get(target).zone, Zone::Exile);
        assert!(crossed.objects.get(target).tapped);
        assert_eq!(crossed.objects.get(target).zone, Zone::Battlefield);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("eternal_pauper_e6a_v1.rs")));
    }

    #[test]
    fn pauper_stream_stops_before_shuffle_and_knowledge_reset() {
        // A single opposing card mills without an intervening graveyard order choice.
        let island = card_def::card_id_by_name("Island").unwrap();
        let mut state =
            GameState::new_from_libraries(&[island; 8], &[island], crate::rl::card_name, 17);
        state.step = Step::Main1;
        state.reveal_library_top(P0, P0, 2);
        let card = put(&mut state, P0, "Lightning Bolt", Zone::Graveyard);
        let spell = put(&mut state, P0, "Stream of Thought", Zone::Hand);
        state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Player(P1)],
        );
        let pick = Target::Object(card);
        assert!(matches!(answer_and_advance(&mut state, Action::Pass),
            Decision::ChooseEffectTargets { legal_targets, .. } if legal_targets.contains(&pick)));
        let ((fit, _), (crossed, halt)) = at_bound(
            &state,
            spell,
            |s| answer_and_advance(s, Action::ChooseEffectTarget(pick)),
            zone_receipt(card, Zone::Graveyard, Zone::Library),
        );
        assert_eq!(halt, bound_halt(spell));
        assert_eq!(fit.objects.get(card).zone, Zone::Library);
        assert_eq!(crossed.objects.get(card).zone, Zone::Library);
        assert_ne!(fit.legacy_rng(), state.legacy_rng());
        assert_eq!(crossed.legacy_rng(), state.legacy_rng());
        assert!(fit.known_library_cards(P0, P0).is_empty());
        for known in state.known_library_cards(P0, P0) {
            assert!(crossed
                .known_library_cards(P0, P0)
                .iter()
                .any(|entry| entry.object == known.object && entry.position == known.position + 1));
        }
    }

    #[test]
    fn pauper_spliced_ritual_stops_before_breach_frame() {
        use crate::effect::{EffectContinuation, EffectFrame};
        use crate::eternal_cards_v1::{e3, EternalOpV1};
        use crate::eternal_pauper_e8b_v1::E8bOpV1;

        let mut state = world();
        let spell = put(&mut state, P0, "Ethereal Haze", Zone::Hand);
        put(&mut state, P0, "Desperate Ritual", Zone::Hand);
        put(&mut state, P0, "Through the Breach", Zone::Hand);
        state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::R.pool_index()] = 3;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
        cast(&mut state, spell);
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectOption {
                option_count: 4,
                ..
            }
        ));
        step(&mut state, Action::ChooseEffectOption(3)).unwrap();
        before_resolution(&mut state, spell, StackItemKind::Spell, &[]);
        // Hold Haze's second instruction so the driver cannot drop its frames on halt.
        let item = state.stack.pop().unwrap();
        let ctx = resolution_exec_ctx_v1(&state, &item, None, Vec::new());
        let op = EternalOpV1::E8bV1(E8bOpV1::SplicedRitualsV1);
        let ((fit, (done, frames)), (crossed, (stopped, late))) = at_bound(
            &state,
            spell,
            |s| {
                let mut pending = EffectContinuation {
                    resolving_item: item.clone(),
                    ctx: ctx.clone(),
                    frames: Vec::new(),
                    choice: None,
                    answered_choice_guard: None,
                };
                let result = e3::drive(s, &mut pending, &op, vec![1]);
                (result, pending.frames)
            },
            |ev| matches!(ev, CommittedEvent::ManaAdded { player: P0, .. }),
        );
        assert_eq!(done, Ok(false));
        assert_eq!(
            frames,
            vec![EffectFrame::Program {
                op: crate::eternal_cube_c9c_v1::spliced_through_the_breach(),
                path: vec![1],
            }]
        );
        assert_eq!(fit.players[0].mana_pool[ManaColor::R.pool_index()], 3);
        assert_eq!(crossed.players[0].mana_pool, fit.players[0].mana_pool);
        assert!(stopped.is_err());
        assert!(late.is_empty());
    }

    // Apply the issued answer through E3, retaining the local continuation to
    // distinguish an early exit from a late frame discarded by the outer driver.
    fn finish_pauper_selection(state: &mut GameState) -> (Vec<effect::EffectFrame>, Vec<String>) {
        let mut pending = state.engine.pending_effect.take().unwrap();
        let Some(effect::EffectFrame::EternalSelectionV1 { choice, selected }) =
            pending.frames.pop()
        else {
            panic!("expected the answered Pauper selection");
        };
        deferred_sites_v1::take();
        let result =
            crate::eternal_cards_v1::e3::finish_selection(state, &mut pending, &choice, &selected);
        if state.engine.halted.is_some() {
            assert!(result.is_err());
        } else {
            assert_eq!(result, Ok(false));
        }
        (pending.frames, deferred_sites_v1::take())
    }

    #[test]
    fn pauper_kun_lun_stops_at_discard_sacrifice_marker_or_move_before_draw() {
        let mut state = world();
        let warrior = put(&mut state, P0, "K'un-Lun Warrior", Zone::Hand);
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        let temper = put(&mut state, P0, "Fiery Temper", Zone::Hand);
        let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
        state.players[0].mana_pool[ManaColor::R.pool_index()] = 2;
        cast(&mut state, warrior);
        before_resolution(&mut state, warrior, StackItemKind::TriggeredAbility, &[]);
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::ChooseEffectTargets { .. }
        ));
        for (payment, zone) in [
            (bolt, Zone::Graveyard),
            (temper, Zone::Exile),
            (ring, Zone::Battlefield),
            (ring, Zone::Graveyard),
        ] {
            let mut answered = state.clone();
            step(
                &mut answered,
                Action::ChooseEffectTarget(Target::Object(payment)),
            )
            .unwrap();
            let ((fit, (frames, _)), (crossed, (late, deferred))) = at_bound(
                &answered,
                warrior,
                finish_pauper_selection,
                |event| match zone {
                    Zone::Battlefield => {
                        matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == ring)
                    }
                    _ => zone_receipt(payment, state.objects.get(payment).zone, zone)(event),
                },
            );
            assert!(matches!(
                frames.as_slice(),
                [effect::EffectFrame::Program {
                    op: effect::EffectOp::DrawCards { count: 1, .. },
                    ..
                }]
            ));
            assert!(late.is_empty());
            assert_eq!(crossed.objects.get(payment).zone, zone);
            assert!(!deferred
                .iter()
                .any(|site| site.contains("eternal_pauper_pf1a_v1.rs")));
            if payment == temper {
                assert!(fit
                    .engine
                    .pending_triggers
                    .iter()
                    .any(|t| t.source == temper && t.is_madness_offer));
                assert!(crossed.engine.pending_triggers.is_empty());
            } else if payment == ring {
                assert_eq!(fit.objects.get(ring).zone, Zone::Graveyard);
            } else {
                assert_eq!(fit.objects.get(bolt).zone, Zone::Graveyard);
            }
        }
    }

    #[test]
    fn pauper_insight_stops_at_hand_batch_before_graveyard_frame() {
        let mut state = world();
        let spell = put(&mut state, P0, "Kruphix's Insight", Zone::Hand);
        let card = put(&mut state, P0, "Rancor", Zone::Library);
        state.players[0].library.rotate_right(1);
        state.players[0].mana_pool[ManaColor::G.pool_index()] = 3;
        cast(&mut state, spell);
        before_resolution(&mut state, spell, StackItemKind::Spell, &[]);
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::ChooseEffectTargets { .. }
        ));
        step(&mut state, Action::ChooseEffectTarget(Target::Object(card))).unwrap();
        let ((fit, (frames, _)), (crossed, (late, _))) = at_bound(
            &state,
            spell,
            finish_pauper_selection,
            zone_receipt(card, Zone::Library, Zone::Hand),
        );
        assert_eq!(fit.objects.get(card).zone, Zone::Hand);
        let [effect::EffectFrame::MoveObjectsBatch {
            objects,
            to_zone: Zone::Graveyard,
            preserve_known_identity: true,
            ..
        }] = frames.as_slice()
        else {
            panic!("expected the remaining revealed cards in a graveyard batch");
        };
        assert!(objects
            .iter()
            .map(|b| b.object)
            .eq(state.players[0].library[1..6].iter().copied()));
        assert_eq!(crossed.objects.get(card).zone, Zone::Hand);
        assert!(late.is_empty());
    }

    #[test]
    fn pauper_rescue_the_foal_stops_at_exile_before_return() {
        let mut state = world();
        let target = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let spell = put(&mut state, P0, "Pegasus Guardian", Zone::Hand);
        state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
        cast(&mut state, spell);
        if let Decision::ChooseSpellMode { .. } = advance_until_decision(&mut state) {
            step(&mut state, Action::ChooseSpellMode(1)).unwrap();
        }
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Object(target)],
        );
        let ((fit, _), (crossed, (halt, deferred))) = at_bound(
            &state,
            spell,
            |s| trace_deferrals(s, Action::Pass),
            zone_receipt(target, Zone::Battlefield, Zone::Exile),
        );
        assert_eq!(halt, bound_halt(spell));
        assert_eq!(fit.objects.get(target).zone, Zone::Battlefield);
        assert_eq!(fit.objects.get(target).zone_change_count, 2);
        assert_eq!(crossed.objects.get(target).zone, Zone::Exile);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("eternal_pauper_pf2b_v1.rs")));
    }

    #[test]
    fn nacatl_avenger_crossing_stops_before_the_reflexive_damage_trigger() {
        let mut state = world();
        let ajani = put(&mut state, P0, "Ajani, Nacatl Pariah", Zone::Battlefield);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(ajani, Zone::Exile));
        event::propose_and_commit(
            &mut state,
            ProposedEvent::transformed_battlefield_return(ajani, 1, P0),
        );
        assert_eq!(state.objects.get(ajani).v4.face_index, 1);
        put(&mut state, P0, "Amped Raptor", Zone::Battlefield);
        activate(&mut state, ajani, 1);
        before_resolution(&mut state, ajani, StackItemKind::ActivatedAbility, &[]);

        let cat = card_def::card_id_by_name("Cat Warrior Token").unwrap();
        let ((fit, offer), (crossed, stopped)) = at_bound(
            &state,
            ajani,
            |s| answer_and_advance(s, Action::Pass),
            |e| matches!(e, CommittedEvent::CreateToken { token_def, controller: P0, .. } if *token_def == cat),
        );
        assert_eq!(stopped, bound_halt(ajani));
        // The crossing keeps the Cat's creation receipt. The reflexive
        // trigger would still be in this private queue before collection.
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.e5b.queued_triggers.is_empty()));
        assert_eq!(crossed.players[P1.index()].life, 20);
        // Finish the same interval through the public driver to get a
        // fresh budget for answering the exact-fit trigger's target.
        step(&mut state, Action::Pass).unwrap();
        assert_eq!(advance_until_decision(&mut state), offer);
        assert_eq!(state, fit);
        assert!(
            matches!(offer, Decision::ChooseTargets { spell, ref legal_targets, .. }
            if spell == ajani && legal_targets.contains(&Target::Player(P1)))
        );
        before_resolution(
            &mut state,
            ajani,
            StackItemKind::TriggeredAbility,
            &[Target::Player(P1)],
        );
        step(&mut state, Action::Pass).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(
            state.players[P1.index()].life,
            18,
            "Raptor and the Cat Warrior"
        );
    }

    #[test]
    fn spirit_guide_exile_stops_before_the_mana_event() {
        for (name, color) in [
            ("Elvish Spirit Guide", ManaColor::G),
            ("Simian Spirit Guide", ManaColor::R),
        ] {
            let mut state = world();
            let guide = put(&mut state, P0, name, Zone::Hand);
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { activatable_abilities, .. }
                    if activatable_abilities.contains(&(guide, 0))
            ));
            let ((fit, _), (crossed, (stopped, deferred))) = at_bound(
                &state,
                guide,
                |s| trace_deferrals(s, Action::ActivateAbility(guide, 0)),
                zone_receipt(guide, Zone::Hand, Zone::Exile),
            );
            assert_eq!(stopped, bound_halt(guide));
            for s in [&fit, &crossed] {
                assert_eq!(s.objects.get(guide).zone, Zone::Exile);
                assert!(s.stack.is_empty());
            }
            assert_eq!(fit.players[0].mana_pool[color.pool_index()], 1);
            assert_eq!(crossed.players[0].mana_pool, state.players[0].mana_pool);
            // The lower event guard already suppresses mana on a crossed
            // world. The ability must also stop before proposing that event.
            assert!(
                !deferred.iter().any(|site| {
                    site.contains("eternal_e9b_v1.rs")
                        || site
                            .replace('\\', "/")
                            .contains("eternal_legacy_e9a_v1/statics.rs")
                }),
                "{deferred:?}"
            );
        }
    }

    fn regeneration_pair(state: &mut GameState) -> [ObjectId; 2] {
        let pair = [
            put(state, P0, "Masticore", Zone::Battlefield),
            put(state, P0, "Masticore", Zone::Battlefield),
        ];
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 4;
        for id in pair {
            state.objects.get_mut(id).damage = 2;
        }
        for id in pair {
            activate(state, id, 1);
            before_resolution(state, id, StackItemKind::ActivatedAbility, &[]);
            step(state, Action::Pass).unwrap();
        }
        assert!(matches!(
            advance_until_decision(state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.eternal_v1.as_ref().unwrap().e7b.shields.len(), 2);
        pair
    }

    #[test]
    fn regeneration_tap_stops_both_a_destroy_batch_and_a_lethal_damage_sweep() {
        for lethal_damage in [false, true] {
            let mut state = world();
            // Victims on either side of the shielded pair must move together.
            let earlier = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
            let [first, second] = regeneration_pair(&mut state);
            let later = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
            state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
            let source = if lethal_damage {
                let spell = put(&mut state, P0, "Pyroclasm", Zone::Hand);
                state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
                cast(&mut state, spell);
                before_resolution(&mut state, spell, StackItemKind::Spell, &[]);
                spell
            } else {
                let disk = put(&mut state, P0, "Nevinyrral's Disk", Zone::Battlefield);
                state.objects.get_mut(disk).tapped = false;
                activate(&mut state, disk, 0);
                before_resolution(&mut state, disk, StackItemKind::ActivatedAbility, &[]);
                disk
            };
            for tapped in [first, second] {
                let (fit, crossed) = resolve_at_bound(
                    &state,
                    source,
                    |event| matches!(event, CommittedEvent::Tap { object } if *object == tapped),
                );
                for id in [first, second] {
                    let live = fit.objects.get(id);
                    assert_eq!(live.zone, Zone::Battlefield);
                    assert!(live.tapped);
                    assert_eq!(live.damage, 0);
                }
                assert!(fit.eternal_v1.as_ref().unwrap().e7b.shields.is_empty());
                for id in [earlier, later] {
                    assert_eq!(fit.objects.get(id).zone, Zone::Graveyard);
                    assert_eq!(crossed.objects.get(id).zone, Zone::Battlefield);
                }

                let damage = if lethal_damage { 4 } else { 2 };
                assert!(crossed.objects.get(first).tapped);
                assert_eq!(
                    crossed.objects.get(first).damage,
                    if tapped == first { damage } else { 0 }
                );
                assert_eq!(crossed.objects.get(second).tapped, tapped == second);
                assert_eq!(crossed.objects.get(second).damage, damage);
                let shields = &crossed.eternal_v1.as_ref().unwrap().e7b.shields;
                assert_eq!(shields.len(), usize::from(tapped == first));
                if tapped == first {
                    assert_eq!(shields[0].0.object, second);
                }
            }
        }
    }

    #[test]
    fn regeneration_tap_precedes_clearing_deathtouch_and_leaving_combat() {
        use crate::eternal_vintage_e7b_v1::statics::{
            add_regeneration_shield, regenerate_from_damage,
        };
        use crate::step_bound_v1::{
            receipt_tests_v1::{around_receipt, start_at},
            steps_since_decision_v1, STEP_BOUND_V1,
        };

        // A shielded attacker has taken deathtouch damage from its blocker.
        let mut state = world();
        let attacker = put(&mut state, P0, "Masticore", Zone::Battlefield);
        let blocker = put(&mut state, P1, "Baleful Strix", Zone::Battlefield);
        state.engine.combat.attackers.push(attacker);
        state
            .engine
            .combat
            .blocked_by
            .push((attacker, vec![blocker]));
        let live = state.objects.get_mut(attacker);
        live.damage = 1;
        live.v4.deathtouch_damage = true;
        add_regeneration_shield(&mut state, attacker);
        let ((fit, replaced), (crossed, stopped)) = around_receipt(
            &state,
            |s| regenerate_from_damage(s, attacker),
            |event| matches!(event, CommittedEvent::Tap { object } if *object == attacker),
        );
        assert!(replaced.unwrap());
        assert!(stopped.is_err());
        assert!(crossed.objects.get(attacker).tapped);
        assert_eq!(crossed.objects.get(attacker).damage, 1);
        assert!(crossed.objects.get(attacker).v4.deathtouch_damage);
        assert_eq!(crossed.engine.combat, state.engine.combat);
        assert!(crossed.eternal_v1.as_ref().unwrap().e7b.shields.is_empty());

        // Already tapped means no tap event, even with zero steps left.
        state.objects.get_mut(attacker).tapped = true;
        let before = state.engine.event_history.len();
        start_at(&mut state, STEP_BOUND_V1);
        assert!(regenerate_from_damage(&mut state, attacker).unwrap());
        assert_eq!(state.engine.event_history.len(), before);
        for s in [&state, &fit] {
            assert_eq!(steps_since_decision_v1(s), STEP_BOUND_V1);
            assert!(s.objects.get(attacker).tapped);
            assert_eq!(s.objects.get(attacker).damage, 0);
            assert!(!s.objects.get(attacker).v4.deathtouch_damage);
            assert!(s.engine.combat.attackers.is_empty());
            assert!(s.engine.combat.blocked_by.is_empty());
            assert!(s.eternal_v1.as_ref().unwrap().e7b.shields.is_empty());
        }
    }

    #[test]
    fn suspend_exile_crossing_stops_before_time_counters_and_tracking() {
        for (name, amount) in [("Gaea's Will", 4), ("Rift Sower", 2)] {
            let mut state = world();
            let card = put(&mut state, P0, name, Zone::Hand);
            state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 1;
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { activatable_abilities, .. }
                    if activatable_abilities.contains(&(card, 0))
            ));

            let ((fit, completed), (crossed, stopped)) = at_bound(
                &state,
                card,
                |branch| step(branch, Action::ActivateAbility(card, 0)),
                zone_receipt(card, Zone::Hand, Zone::Exile),
            );
            completed.unwrap();
            stopped.unwrap();
            for branch in [&fit, &crossed] {
                assert_eq!(branch.objects.get(card).zone, Zone::Exile);
                assert_eq!(
                    branch.players[P0.index()].mana_pool[ManaColor::G.pool_index()],
                    0
                );
                assert!(branch.stack.is_empty());
            }
            let link = ObjectLinkV4 {
                object: card,
                zone_change_count: fit.objects.get(card).zone_change_count,
            };
            assert_eq!(fit.objects.get(card).v4.time_counters_v1, amount);
            assert_eq!(fit.eternal_v1.as_ref().unwrap().e7a.suspended, [link]);
            assert_eq!(crossed.objects.get(card).v4.time_counters_v1, 0);
            assert!(crossed
                .eternal_v1
                .as_ref()
                .is_none_or(|e| e.e7a.suspended.is_empty()));
        }
    }

    #[test]
    fn spider_man_copied_chapter_crossing_stops_before_reflexive_exile() {
        use crate::eternal_cards_v1::EternalOpV1;
        use crate::eternal_cube_c8b_v1::C8bOpV1;
        use crate::standard_cards_v1::StandardOpV1;

        let mut state = world();
        let donor = put(&mut state, P1, "Summon: Bahamut", Zone::Graveyard);
        let card = ObjectLinkV4 {
            object: donor,
            zone_change_count: state.objects.get(donor).zone_change_count,
        };
        let spider = put(&mut state, P0, "Superior Spider-Man", Zone::Hand);
        let pool = &mut state.players[P0.index()].mana_pool;
        pool[ManaColor::U.pool_index()] = 1;
        pool[ManaColor::B.pool_index()] = 1;
        pool[ManaColor::C.pool_index()] = 2;
        cast(&mut state, spider);
        before_resolution(&mut state, spider, StackItemKind::Spell, &[]);
        step(&mut state, Action::Pass).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectOption { source, option_count: 2, .. } if source == spider
        ));

        // The first chapter follows the copy receipt and precedes the reflexive trigger.
        let ((fit, completed), (crossed, stopped)) = at_bound(
            &state,
            spider,
            |state| step(state, Action::ChooseEffectOption(1)),
            |event| {
                matches!(event, CommittedEvent::SagaChapter { source, chapter: 1, .. }
                if *source == spider)
            },
        );
        completed.unwrap();
        stopped.unwrap();
        for branch in [&fit, &crossed] {
            assert_eq!(branch.objects.get(spider).counters.lore, 1);
            assert_eq!(branch.objects.get(donor).zone, Zone::Graveyard);
            assert_eq!(
                branch.objects.get(donor).zone_change_count,
                card.zone_change_count
            );
            assert!(branch
                .engine
                .event_history
                .range_v2(state.engine.event_history.len()..)
                .iter()
                .any(|event| matches!(event, CommittedEvent::CopyEntryProvenanceV1 { .. })));
        }
        let exile = EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::C8bV1(
            C8bOpV1::SuperiorSpiderManExileV1 { card },
        )));
        assert!(fit
            .engine
            .pending_triggers
            .iter()
            .any(|trigger| trigger.source == spider && trigger.effect == exile));
        assert_eq!(
            crossed.engine.pending_triggers,
            state.engine.pending_triggers
        );
    }

    #[test]
    fn denial_upkeep_crossing_stops_the_delayed_observer_tail() {
        use crate::eternal_cards_v1::owned_draws_v1::{denial, JournalV1};
        let mut state = world();
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
        let denial = put(&mut state, P1, "Arcane Denial", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, bolt);
        assert!(
            matches!(advance_until_decision(&mut state), Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Player(P1)))
        );
        step(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        step(&mut state, Action::Pass).unwrap();
        state.players[P1.index()].mana_pool[ManaColor::U.pool_index()] = 2;
        cast(&mut state, denial);
        before_resolution(
            &mut state,
            denial,
            StackItemKind::Spell,
            &[Target::Object(bolt)],
        );
        answer_and_advance(&mut state, Action::Pass);
        assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(denial).zone, Zone::Graveyard);
        pass_to_step_end(&mut state, P0, Step::End);
        let queued = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(journal.as_ref(), JournalV1::DenialV1(denial::JournalV1::Queued { .. })))
        };
        let (fit, crossed) = resolve_at_bound(&state, denial, queued);
        assert_eq!(
            fit.engine
                .event_history
                .iter()
                .filter(|e| queued(e))
                .count(),
            2
        );
        assert_eq!(
            crossed
                .engine
                .event_history
                .iter()
                .filter(|e| queued(e))
                .count(),
            1
        );
    }

    #[test]
    fn teferi_ultimate_crossing_stops_before_shuffling_the_library() {
        let mut state = world();
        let teferi = put(&mut state, P0, "Teferi, Temporal Pilgrim", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 5;
        cast(&mut state, teferi);
        before_resolution(&mut state, teferi, StackItemKind::Spell, &[]);
        answer_and_advance(&mut state, Action::Pass);
        crate::planeswalker_v1::change_loyalty_effect(&mut state, teferi, 8);
        assert_eq!(crate::planeswalker_v1::loyalty(&state, teferi), Some(12));
        let moved = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let bounce = put(&mut state, P1, "Tolarian Terror", Zone::Battlefield);
        activate(&mut state, teferi, 2);
        before_resolution(
            &mut state,
            teferi,
            StackItemKind::ActivatedAbility,
            &[Target::Player(P1)],
        );
        assert!(
            matches!(answer_and_advance(&mut state, Action::Pass), Decision::ChooseEffectTargets { player: P1, legal_targets, .. }
            if legal_targets.contains(&Target::Object(bounce)))
        );
        let ((fit, _), (crossed, _)) = at_bound(
            &state,
            teferi,
            |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(bounce))),
            zone_receipt(moved, Zone::Battlefield, Zone::Library),
        );
        assert_eq!(fit.objects.get(bounce).zone, Zone::Hand);
        assert_eq!(fit.objects.get(moved).zone, Zone::Library);
        assert_eq!(crossed.objects.get(moved).zone, Zone::Library);
        assert_eq!(
            crossed.players[P1.index()]
                .library
                .iter()
                .copied()
                .filter(|&id| id != moved)
                .collect::<Vec<_>>(),
            state.players[P1.index()].library,
        );
    }

    #[test]
    fn vacuum_return_crossing_stops_before_scanning_the_arrival_roster() {
        let mut state = world();
        let vacuum = put(&mut state, P0, "Ghost Vacuum", Zone::Battlefield);
        let exiles = [
            put(&mut state, P1, "Llanowar Elves", Zone::Graveyard),
            put(&mut state, P1, "Llanowar Elves", Zone::Graveyard),
        ];
        for card in exiles {
            activate(&mut state, vacuum, 0);
            before_resolution(
                &mut state,
                vacuum,
                StackItemKind::ActivatedAbility,
                &[Target::Object(card)],
            );
            answer_and_advance(&mut state, Action::Pass);
            assert_eq!(state.objects.get(card).zone, Zone::Exile);
            state.objects.get_mut(vacuum).tapped = false;
        }
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 6;
        activate(&mut state, vacuum, 1);
        before_resolution(&mut state, vacuum, StackItemKind::ActivatedAbility, &[]);
        let (fit, crossed) = resolve_at_bound(
            &state,
            vacuum,
            |event| matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Exile, to: Zone::Battlefield, .. } if exiles.contains(object)),
        );
        assert!(exiles
            .iter()
            .all(|&card| fit.objects.get(card).zone == Zone::Battlefield));
        assert_eq!(fit.eternal_v1.as_ref().unwrap().s1g.spirits.len(), 2);
        assert_eq!(crossed.eternal_v1.as_ref().unwrap().s1g.spirits.len(), 2);
    }

    #[test]
    fn golos_crossing_stops_before_installing_play_permissions() {
        let mut state = world();
        let golos = put(&mut state, P0, "Golos, Tireless Pilgrim", Zone::Battlefield);
        let top = state.players[P0.index()].library[0];
        state.players[P0.index()].mana_pool = [1; 6];
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        activate(&mut state, golos, 0);
        before_resolution(&mut state, golos, StackItemKind::ActivatedAbility, &[]);
        let (fit, crossed) =
            resolve_at_bound(&state, golos, zone_receipt(top, Zone::Library, Zone::Exile));
        assert_eq!(fit.engine.exile_play_permissions.len(), 3);
        assert!(crossed.engine.exile_play_permissions.is_empty());
    }

    #[test]
    fn research_desk_crossing_stops_before_inspecting_the_exile_roster() {
        let mut state = world();
        let desk = put(&mut state, P0, "Mishra's Research Desk", Zone::Battlefield);
        let top = state.players[P0.index()].library[0];
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 1;
        activate(&mut state, desk, 0);
        before_resolution(&mut state, desk, StackItemKind::ActivatedAbility, &[]);
        let ((_, decision), (_, _)) = at_bound(
            &state,
            desk,
            |state| answer_and_advance(state, Action::Pass),
            zone_receipt(top, Zone::Library, Zone::Exile),
        );
        assert!(
            matches!(decision, Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(top)))
        );
    }

    #[test]
    fn petradon_crossing_stops_before_recording_the_exiled_land_roster() {
        let mut state = world();
        let giant = put(&mut state, P0, "Petradon", Zone::Hand);
        let lands = [
            put(&mut state, P0, "Forest", Zone::Battlefield),
            put(&mut state, P1, "Island", Zone::Battlefield),
        ];
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 2;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 6;
        cast(&mut state, giant);
        before_resolution(
            &mut state,
            giant,
            StackItemKind::TriggeredAbility,
            &lands.map(Target::Object),
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            giant,
            |event| matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Exile, .. } if lands.contains(object)),
        );
        assert_eq!(
            fit.eternal_v1.as_ref().unwrap().p2c.petradon_exiled.len(),
            1
        );
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.p2c.petradon_exiled.is_empty()));
    }

    #[test]
    fn crypt_incursion_crossing_stops_before_counting_exiled_creatures() {
        let mut state = world();
        let spell = put(&mut state, P0, "Crypt Incursion", Zone::Hand);
        let targets = [
            put(&mut state, P1, "Llanowar Elves", Zone::Graveyard),
            put(&mut state, P1, "Llanowar Elves", Zone::Graveyard),
        ];
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 3;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Player(P1)],
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            spell,
            |event| matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Graveyard, to: Zone::Exile, .. } if targets.contains(object)),
        );
        assert_eq!(
            fit.players[P0.index()].life,
            state.players[P0.index()].life + 6
        );
        assert_eq!(
            crossed.players[P0.index()].life,
            state.players[P0.index()].life
        );
    }

    #[test]
    fn yorion_crossing_stops_before_queueing_end_step_return() {
        let mut state = world();
        let yorion = put(&mut state, P0, "Yorion, Sky Nomad", Zone::Hand);
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        put(&mut state, P0, "Sol Ring", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 5;
        cast(&mut state, yorion);
        before_resolution(&mut state, yorion, StackItemKind::TriggeredAbility, &[]);
        assert!(
            matches!(answer_and_advance(&mut state, Action::Pass), Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(elf)))
        );
        assert!(matches!(
            answer_and_advance(&mut state, Action::ChooseEffectTarget(Target::Object(elf))),
            Decision::ChooseEffectTargets {
                can_finish: true,
                ..
            }
        ));
        let ((fit, _), (crossed, _)) = at_bound(
            &state,
            yorion,
            |state| answer_and_advance(state, Action::FinishEffectSelection),
            zone_receipt(elf, Zone::Battlefield, Zone::Exile),
        );
        assert_eq!(
            fit.eternal_v1.as_ref().unwrap().e8a.end_step_returns.len(),
            1
        );
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.e8a.end_step_returns.is_empty()));
    }

    #[test]
    fn replenish_crossing_stops_before_the_aura_attachment_loop() {
        let mut state = world();
        let replenish = put(&mut state, P0, "Replenish", Zone::Hand);
        let growth = put(&mut state, P0, "Wild Growth", Zone::Graveyard);
        let host = put(&mut state, P0, "Forest", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 4;
        cast(&mut state, replenish);
        before_resolution(&mut state, replenish, StackItemKind::Spell, &[]);
        assert!(
            matches!(answer_and_advance(&mut state, Action::Pass), Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(host)))
        );
        let ((fit, _), (crossed, _)) = at_bound(
            &state,
            replenish,
            |state| answer_and_advance(state, Action::ChooseEffectTarget(Target::Object(host))),
            zone_receipt(growth, Zone::Graveyard, Zone::Battlefield),
        );
        assert_eq!(
            fit.objects
                .get(growth)
                .v4
                .attached_to
                .map(|link| link.object),
            Some(host)
        );
        assert!(crossed.objects.get(growth).v4.attached_to.is_none());
    }

    #[test]
    fn scrounger_cost_crossing_stops_before_bottoming_the_other_cards() {
        let mut state = world();
        let scrounger = put(&mut state, P0, "Battlefield Scrounger", Zone::Battlefield);
        let graveyard: Vec<_> = (0..7)
            .map(|_| put(&mut state, P0, "Forest", Zone::Graveyard))
            .collect();
        activate(&mut state, scrounger, 0);
        for &card in &graveyard[..2] {
            assert!(
                matches!(advance_until_decision(&mut state), Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&card))
            );
            step(&mut state, Action::ChooseCostTarget(card)).unwrap();
        }
        assert!(
            matches!(advance_until_decision(&mut state), Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&graveyard[2]))
        );
        let ((fit, _), (crossed, (_, deferred))) = at_bound(
            &state,
            scrounger,
            |state| trace_deferrals(state, Action::ChooseCostTarget(graveyard[2])),
            |event| matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Graveyard, to: Zone::Library, .. } if graveyard[..3].contains(object)),
        );
        assert_eq!(fit.players[P0.index()].graveyard.len(), 4);
        assert_eq!(crossed.players[P0.index()].graveyard.len(), 6);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("eternal_premodern_p1a_v1.rs")));
    }

    #[test]
    fn sylvan_library_crossing_stops_before_processing_the_next_card() {
        let mut state = world();
        let library = put(&mut state, P0, "Sylvan Library", Zone::Battlefield);
        pass_to_step_end(&mut state, P0, Step::Upkeep);
        step(&mut state, Action::Pass).unwrap();
        before_resolution(&mut state, library, StackItemKind::TriggeredAbility, &[]);
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::ChooseEffectOption {
                option_count: 2,
                ..
            }
        ));
        let Decision::ChooseEffectTargets { legal_targets, .. } =
            answer_and_advance(&mut state, Action::ChooseEffectOption(0))
        else {
            panic!("Sylvan Library selects two drawn cards");
        };
        let choices = [legal_targets[0], legal_targets[1]];
        answer_and_advance(&mut state, Action::ChooseEffectTarget(choices[0]));
        assert!(matches!(
            answer_and_advance(&mut state, Action::ChooseEffectTarget(choices[1])),
            Decision::ChooseEffectTargets {
                can_finish: true,
                ..
            }
        ));

        let ((returned, _), (crossed, (_, return_deferrals))) = at_bound(
            &state,
            library,
            |state| trace_deferrals(state, Action::FinishEffectSelection),
            |event| {
                matches!(
                    event,
                    CommittedEvent::ZoneChange {
                        from: Zone::Hand,
                        to: Zone::Library,
                        ..
                    }
                )
            },
        );
        assert_eq!(
            crossed.players[P0.index()].library.len(),
            returned.players[P0.index()].library.len() - 1
        );
        assert!(!return_deferrals
            .iter()
            .any(|site| site.contains("eternal_premodern_p1a_v1.rs")));
        assert!(matches!(
            answer_and_advance(&mut state, Action::ChooseEffectTarget(choices[0])),
            Decision::ChooseEffectTargets {
                can_finish: true,
                ..
            }
        ));
        let ((kept, _), (crossed, (_, keep_deferrals))) = at_bound(
            &state,
            library,
            |state| trace_deferrals(state, Action::ChooseEffectTarget(choices[1])),
            |event| {
                matches!(
                    event,
                    CommittedEvent::LifeLoss {
                        player: P0,
                        amount: 4
                    }
                )
            },
        );
        assert_eq!(
            crossed.players[P0.index()].life,
            kept.players[P0.index()].life + 4
        );
        assert!(!keep_deferrals
            .iter()
            .any(|site| site.contains("eternal_premodern_p1a_v1.rs")));
    }

    #[test]
    fn lockdown_crossing_stops_before_linking_the_first_exile() {
        let mut state = world();
        let victims = [
            put(&mut state, P0, "Llanowar Elves", Zone::Battlefield),
            put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
        ];
        let lockdown = put(&mut state, P0, "Temporary Lockdown", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 3;
        cast(&mut state, lockdown);
        before_resolution(&mut state, lockdown, StackItemKind::TriggeredAbility, &[]);
        let (fit, crossed) = resolve_at_bound(&state, lockdown, |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Exile, .. }
                if victims.contains(object))
        });
        assert_eq!(fit.engine.linked_exile_records.len(), 2);
        assert!(crossed.engine.linked_exile_records.is_empty());
        assert_eq!(crossed.objects.get(victims[1]).zone, Zone::Battlefield);
    }

    #[test]
    fn hatchery_mana_and_death_crossings_stop_observers_and_token_loop() {
        let mut state = world();
        let hatchery = put(&mut state, P0, "Eumidian Hatchery", Zone::Battlefield);
        let mana = Action::ActivateManaAbility(hatchery);
        advance_until_decision(&mut state);
        let ((_, _), (mut crossed, _)) = at_bound(
            &state,
            hatchery,
            |state| answer_and_advance(state, mana.clone()),
            |event| matches!(event, CommittedEvent::Tap { object } if *object == hatchery),
        );
        let counters = |state: &GameState| {
            crate::eternal_legacy_e9a_v1::statics::hatchling_counters(state, hatchery)
        };
        assert_eq!(counters(&crossed), 0);
        crate::step_bound_v1::late_writes_v1::take();
        crate::eternal_pauper_e6b_v1::after_tapped_for_mana(&mut crossed, hatchery);
        assert!(crate::step_bound_v1::late_writes_v1::take().is_empty());
        crate::eternal_legacy_e9a_v1::statics::after_tapped_for_mana(&mut crossed, hatchery);
        assert_eq!(counters(&crossed), 0);

        issue_and_step_for_test(&mut state, mana.clone()).unwrap();
        state.objects.get_mut(hatchery).tapped = false;
        issue_and_step_for_test(&mut state, mana).unwrap();
        assert_eq!(counters(&state), 2);
        let waste = put(&mut state, P0, "Wasteland", Zone::Battlefield);
        activate(&mut state, waste, 0);
        before_resolution(
            &mut state,
            waste,
            StackItemKind::ActivatedAbility,
            &[Target::Object(hatchery)],
        );
        step(&mut state, Action::Pass).unwrap();
        before_resolution(&mut state, hatchery, StackItemKind::TriggeredAbility, &[]);
        let def = card_def::card_id_by_name("Black Insect Token").unwrap();
        let token = |event: &CommittedEvent| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == def);
        let (fit, crossed) = resolve_at_bound(&state, hatchery, token);
        assert_eq!(
            fit.engine.event_history.iter().filter(|e| token(e)).count(),
            2
        );
        assert_eq!(
            crossed
                .engine
                .event_history
                .iter()
                .filter(|e| token(e))
                .count(),
            1
        );
    }

    #[test]
    fn decree_of_justice_stops_after_a_cycled_payment_or_token_crossing() {
        let mut state = world();
        let decree = put(&mut state, P0, "Decree of Justice", Zone::Hand);
        let lands = [
            put(&mut state, P0, "Island", Zone::Battlefield),
            put(&mut state, P0, "Island", Zone::Battlefield),
        ];
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 3;
        activate(&mut state, decree, 0);
        let mut payment = advance_until_decision(&mut state);
        for _ in 0..12 {
            if matches!(payment, Decision::ChooseEffectOption { source, option_count: 3, .. } if source == decree)
            {
                break;
            }
            assert!(matches!(payment, Decision::CastSpellOrPass { .. }));
            payment = answer_and_advance(&mut state, Action::Pass);
        }
        assert!(matches!(
            payment,
            Decision::ChooseEffectOption {
                option_count: 3,
                ..
            }
        ));
        let run = |state: &mut GameState| answer_and_advance(state, Action::ChooseEffectOption(2));
        let def = card_def::card_id_by_name("Soldier Token").unwrap();
        let token = |event: &CommittedEvent| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == def);
        let ((fit, _), (crossed, _)) = at_bound(
            &state,
            decree,
            run,
            |event| matches!(event, CommittedEvent::Tap { object } if lands.contains(object)),
        );
        let (_, (first_token, _)) = at_bound(&state, decree, run, token);
        assert_eq!(
            fit.engine.event_history.iter().filter(|e| token(e)).count(),
            2
        );
        assert!(!crossed.engine.event_history.iter().any(token));
        assert_eq!(
            first_token
                .engine
                .event_history
                .iter()
                .filter(|e| token(e))
                .count(),
            1
        );
    }

    #[test]
    fn boarding_party_crossings_stop_exiling_and_bottoming_loops() {
        let mut state = world();
        let party = put(&mut state, P0, "Boarding Party", Zone::Hand);
        let first = state.players[P0.index()].library[0];
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 5;
        cast(&mut state, party);
        before_resolution(&mut state, party, StackItemKind::TriggeredAbility, &[]);
        for is_bottom in [false, true] {
            let ((fit, _), (crossed, (_, deferred))) = at_bound(
                &state,
                party,
                |state| trace_deferrals(state, Action::Pass),
                |event| {
                    if is_bottom {
                        matches!(
                            event,
                            CommittedEvent::ZoneChange {
                                from: Zone::Exile,
                                to: Zone::Library,
                                ..
                            }
                        )
                    } else {
                        zone_receipt(first, Zone::Library, Zone::Exile)(event)
                    }
                },
            );
            assert!(fit.exile.is_empty());
            assert_eq!(crossed.exile.len(), if is_bottom { 7 } else { 1 });
            assert!(!deferred
                .iter()
                .any(|site| site.contains("eternal_e9b_v1.rs")));
        }
    }

    #[test]
    fn pieces_and_tavern_crossing_stops_before_the_next_selected_card() {
        for (name, candidate, color, colored) in [
            ("Pieces of the Puzzle", "Lightning Bolt", ManaColor::U, 1),
            ("You Meet in a Tavern", "Llanowar Elves", ManaColor::G, 2),
        ] {
            let mut state = world();
            let spell = put(&mut state, P0, name, Zone::Hand);
            let chosen = [
                put(&mut state, P0, candidate, Zone::Library),
                put(&mut state, P0, candidate, Zone::Library),
            ];
            state.players[P0.index()].library.rotate_right(2);
            state.players[P0.index()].mana_pool[color.pool_index()] = colored;
            state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
            cast(&mut state, spell);
            if name == "You Meet in a Tavern" {
                assert!(
                    matches!(advance_until_decision(&mut state), Decision::ChooseSpellMode { ref legal_modes, .. } if legal_modes.contains(&0))
                );
                step(&mut state, Action::ChooseSpellMode(0)).unwrap();
            }
            before_resolution(&mut state, spell, StackItemKind::Spell, &[]);
            assert!(
                matches!(answer_and_advance(&mut state, Action::Pass), Decision::ChooseEffectTargets { ref legal_targets, .. }
                if chosen.iter().all(|&card| legal_targets.contains(&Target::Object(card))))
            );
            let second = answer_and_advance(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(chosen[0])),
            );
            assert!(matches!(
                second,
                Decision::ChooseEffectTargets {
                    max_targets: 2,
                    selected_count: 1,
                    ..
                }
            ));
            let ((fit, _), (crossed, (_, deferred))) = at_bound(
                &state,
                spell,
                |state| {
                    trace_deferrals(state, Action::ChooseEffectTarget(Target::Object(chosen[1])))
                },
                zone_receipt(chosen[0], Zone::Library, Zone::Hand),
            );
            assert_eq!(fit.objects.get(chosen[1]).zone, Zone::Hand);
            assert_eq!(crossed.objects.get(chosen[1]).zone, Zone::Library);
            if name == "You Meet in a Tavern" {
                assert!(fit
                    .known_hand_cards(P1, P0)
                    .iter()
                    .any(|entry| entry.object == chosen[0]));
                assert!(!crossed
                    .known_hand_cards(P1, P0)
                    .iter()
                    .any(|entry| entry.object == chosen[0]));
            }
            assert!(!deferred
                .iter()
                .any(|site| site.contains("eternal_e9b_v1.rs")));
        }
    }

    #[test]
    fn bugler_crossing_stops_before_revealing_the_selected_creature() {
        let mut state = world();
        let bugler = put(&mut state, P0, "Militia Bugler", Zone::Hand);
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Library);
        state.players[P0.index()].library.rotate_right(1);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 3;
        cast(&mut state, bugler);
        before_resolution(&mut state, bugler, StackItemKind::TriggeredAbility, &[]);
        let pick = Target::Object(elf);
        assert!(
            matches!(answer_and_advance(&mut state, Action::Pass), Decision::ChooseEffectTargets { ref legal_targets, .. }
            if legal_targets.contains(&pick))
        );
        let ((fit, _), (crossed, _)) = at_bound(
            &state,
            bugler,
            |state| answer_and_advance(state, Action::ChooseEffectTarget(pick)),
            zone_receipt(elf, Zone::Library, Zone::Hand),
        );
        assert!(fit
            .known_hand_cards(P1, P0)
            .iter()
            .any(|entry| entry.object == elf));
        assert!(!crossed
            .known_hand_cards(P1, P0)
            .iter()
            .any(|entry| entry.object == elf));
    }

    #[test]
    fn nightfall_crossing_stops_after_the_first_daybound_transform() {
        let mut state = world();
        let creatures = [
            put(&mut state, P0, "Outland Liberator", Zone::Hand),
            put(&mut state, P0, "Outland Liberator", Zone::Hand),
        ];
        for creature in creatures {
            state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 2;
            cast(&mut state, creature);
            before_resolution(&mut state, creature, StackItemKind::Spell, &[]);
            step(&mut state, Action::Pass).unwrap();
        }
        pass_to_step_end(&mut state, P1, Step::End);
        assert!(creatures
            .iter()
            .all(|&id| state.objects.get(id).v4.face_index == 0));

        let ((fit, _), (crossed, (_, deferred))) = at_bound(
            &state,
            ObjectId(0),
            |state| {
                deferred_sites_v1::take();
                let decision = answer_and_advance(state, Action::Pass);
                (decision, deferred_sites_v1::take())
            },
            |event| {
                matches!(event, CommittedEvent::Transformed { object, face_index: 1 }
                if creatures.contains(object))
            },
        );
        assert!(creatures
            .iter()
            .all(|&id| fit.objects.get(id).v4.face_index == 1));
        assert_eq!(crossed.objects.get(creatures[0]).v4.face_index, 1);
        assert_eq!(crossed.objects.get(creatures[1]).v4.face_index, 0);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("standard_keywords_v1.rs")));
    }

    #[test]
    fn jailer_return_crossing_blocks_combat_observer_entries() {
        let island = card_def::card_id_by_name("Island").unwrap();
        let mut state = GameState::new_from_libraries_with_starting_player_v1(
            &[island; 20],
            &[island; 20],
            crate::rl::card_name,
            17,
            P1,
        );
        state.step = Step::Main1;
        let jailer = put(&mut state, P1, "Palace Jailer", Zone::Hand);
        let captive = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let frog = put(&mut state, P0, "Psychic Frog", Zone::Battlefield);
        let imp = put(&mut state, P0, "Stinkweed Imp", Zone::Battlefield);
        let curie = put(
            &mut state,
            P0,
            "Curie, Emergent Intelligence",
            Zone::Battlefield,
        );
        let blocker = put(&mut state, P1, "Ledger Shredder", Zone::Battlefield);
        state.players[P1.index()].mana_pool[ManaColor::W.pool_index()] = 4;
        cast(&mut state, jailer);
        before_resolution(&mut state, jailer, StackItemKind::Spell, &[]);
        let Decision::OrderTriggers { pending, .. } = answer_and_advance(&mut state, Action::Pass)
        else {
            panic!("Palace Jailer offers its two enters triggers");
        };
        assert_eq!(pending.len(), 2);
        let monarch = pending
            .iter()
            .position(|trigger| trigger.effect == EffectOp::BecomeMonarch)
            .unwrap();
        step(
            &mut state,
            Action::OrderTriggers(vec![1 - monarch, monarch]),
        )
        .unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(captive))
        ));
        step(&mut state, Action::ChooseTarget(Target::Object(captive))).unwrap();
        before_resolution(&mut state, jailer, StackItemKind::TriggeredAbility, &[]);
        answer_and_advance(&mut state, Action::Pass);
        assert_eq!(state.monarch, Some(P1));
        before_resolution(&mut state, jailer, StackItemKind::TriggeredAbility, &[]);
        answer_and_advance(&mut state, Action::Pass);
        assert_eq!(state.objects.get(captive).zone, Zone::Exile);

        pass_to_step_end(&mut state, P0, Step::BeginCombat);
        step(&mut state, Action::Pass).unwrap();
        assert!(
            matches!(advance_until_decision(&mut state), Decision::DeclareAttackers { ref eligible, .. }
            if [frog, imp, curie].iter().all(|attacker| eligible.contains(attacker)))
        );
        step(&mut state, Action::DeclareAttackers(vec![frog, imp, curie])).unwrap();
        pass_to_step_end(&mut state, P0, Step::DeclareAttackers);
        step(&mut state, Action::Pass).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::DeclareBlockers { .. }
        ));
        step(&mut state, Action::DeclareBlockers(vec![(blocker, imp)])).unwrap();
        pass_to_step_end(&mut state, P0, Step::DeclareBlockers);

        let history_before = state.engine.event_history.len();
        let (fit, mut crossed) = resolve_at_bound(
            &state,
            frog,
            zone_receipt(captive, Zone::Exile, Zone::Battlefield),
        );
        assert_eq!(fit.monarch, Some(P0));
        for source in [frog, imp, curie] {
            assert!(
                fit.stack
                    .iter()
                    .any(|item| item.source == source
                        && item.kind == StackItemKind::TriggeredAbility)
                    || fit
                        .engine
                        .pending_triggers
                        .iter()
                        .any(|trigger| trigger.source == source)
            );
        }
        let combat = crossed
            .engine
            .event_history
            .range_v2(history_before..)
            .to_vec();
        assert!(combat.iter().any(|event| matches!(event, CommittedEvent::Damage { source, target: Target::Player(P1), .. } if *source == frog)));
        assert!(combat.iter().any(|event| matches!(event, CommittedEvent::Damage { source, target: Target::Object(object), .. } if (*source, *object) == (imp, blocker))));

        // Probe each callee with the committed combat batch after the real
        // transfer, independently of the engine dispatcher's own stop.
        let before = crossed.eternal_v1.clone();
        crate::eternal_lurrus_v1::note_combat_damage(&mut crossed, &combat);
        crate::eternal_vintage_e7b_v1::note_combat_damage(&mut crossed, &combat);
        assert_eq!(crossed.eternal_v1, before);
        let hit = history_before + combat.iter().position(|event| {
            matches!(event, CommittedEvent::CombatDamageToPlayer { source, .. } if *source == curie)
        }).expect("Curie's real combat damage marker");
        let log_len = crossed.engine.event_log.len();
        crate::step_bound_v1::late_charges_v1::take();
        crate::eternal_legacy_e7a_v1::curie::record_combat(&mut crossed, hit);
        assert_eq!(crossed.engine.event_log.len(), log_len);
        assert!(crate::step_bound_v1::late_charges_v1::take().is_empty());
    }

    #[test]
    fn wheel_crossing_blocks_discard_observer_entries() {
        let mut state = world();
        let wheel = put(&mut state, P0, "Wheel of Fortune", Zone::Hand);
        let first = put(&mut state, P0, "Mountain", Zone::Hand);
        let second = put(&mut state, P1, "Forest", Zone::Hand);
        put(&mut state, P0, "Hollow One", Zone::Battlefield);
        put(&mut state, P0, "Tourach, Dread Cantor", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, wheel);
        before_resolution(&mut state, wheel, StackItemKind::Spell, &[]);

        let history_before = state.engine.event_history.len();
        let (fit, mut crossed) = resolve_at_bound(
            &state,
            wheel,
            zone_receipt(first, Zone::Hand, Zone::Graveyard),
        );
        assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
        assert_eq!(crossed.objects.get(second).zone, Zone::Hand);

        // Use the live second card and the committed first discard to test
        // the leaf observers with the real crossing already on the meter.
        let before = crossed.eternal_v1.clone();
        crate::eternal_vintage_e7b_v1::statics::note_discard(&mut crossed, second);
        crate::eternal_sideboard_s1b_v1::note_discard(&mut crossed, second);
        crate::eternal_sideboard_s1b_v1::meddling_mage_entry::note_resolution_effect_discards(
            &mut crossed,
            history_before,
        );
        assert_eq!(crossed.eternal_v1, before);
    }

    #[test]
    fn glimpse_end_step_crossings_stop_before_later_spawn_work() {
        let mut state = world();
        let top = state.players[P0.index()].library[..3].to_vec();
        let glimpse = put(&mut state, P0, "Glimpse the Impossible", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        cast(&mut state, glimpse);
        before_resolution(&mut state, glimpse, StackItemKind::Spell, &[]);
        answer_and_advance(&mut state, Action::Pass);
        assert!(top
            .iter()
            .all(|&card| state.objects.get(card).zone == Zone::Exile));
        pass_to_step_end(&mut state, P0, Step::Main2);
        step(&mut state, Action::Pass).unwrap();
        before_resolution(&mut state, glimpse, StackItemKind::TriggeredAbility, &[]);

        let token_def = card_def::card_id_by_name("Eldrazi Spawn Token").unwrap();
        let spawned = |event: &CommittedEvent| matches!(event, CommittedEvent::CreateToken { token_def: def, .. } if *def == token_def);
        let count = |state: &GameState| {
            state
                .engine
                .event_history
                .iter()
                .filter(|e| spawned(e))
                .count()
        };
        let (fit, returned) = resolve_at_bound(&state, glimpse, |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Exile, to: Zone::Graveyard, .. }
                if top.contains(object))
        });
        let (_, created) = resolve_at_bound(&state, glimpse, spawned);
        assert_eq!(count(&fit), 3);
        assert_eq!(count(&returned), 0);
        assert_eq!(count(&created), 1);
    }

    #[test]
    fn woodlot_sacrifice_crossing_stops_before_proposing_depletion_move() {
        let mut state = world();
        let land = put(&mut state, P0, "Hickory Woodlot", Zone::Hand);
        issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
        state.objects.get_mut(land).tapped = false;
        issue_and_step_for_test(&mut state, Action::ActivateManaAbility(land)).unwrap();
        assert_eq!(
            crate::eternal_pauper_e8b_v1::depletion_counters(&state, land),
            1
        );
        state.objects.get_mut(land).tapped = false;
        advance_until_decision(&mut state);
        let ((fit, _), (crossed, (stopped, deferred))) = at_bound(
            &state,
            land,
            |state| {
                deferred_sites_v1::take();
                let decision = answer_and_advance(state, Action::ActivateManaAbility(land));
                (decision, deferred_sites_v1::take())
            },
            |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == land),
        );
        assert_eq!(stopped, bound_halt(land));
        assert_eq!(fit.objects.get(land).zone, Zone::Graveyard);
        assert_eq!(crossed.objects.get(land).zone, Zone::Battlefield);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("eternal_pauper_e8b_v1.rs")));
    }

    #[test]
    fn lagrella_crossings_stop_exile_links_and_return_triggers() {
        let mut state = world();
        let lagrella = put(&mut state, P0, "Lagrella, the Magpie", Zone::Hand);
        let own = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let other = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        for color in [ManaColor::W, ManaColor::U, ManaColor::G] {
            state.players[P0.index()].mana_pool[color.pool_index()] = 1;
        }
        cast(&mut state, lagrella);
        before_resolution(
            &mut state,
            lagrella,
            StackItemKind::TriggeredAbility,
            &[Target::Object(own), Target::Object(other)],
        );
        let (fit, crossed) = resolve_at_bound(&state, lagrella, |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Exile, .. }
                if [own, other].contains(object))
        });
        assert_eq!(fit.engine.linked_exile_records.len(), 2);
        assert!(crossed.engine.linked_exile_records.is_empty());
        answer_and_advance(&mut state, Action::Pass);
        assert_eq!(state.objects.get(own).zone, Zone::Exile);
        assert_eq!(state.objects.get(other).zone, Zone::Exile);

        let swords = put(&mut state, P0, "Swords to Plowshares", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 1;
        cast(&mut state, swords);
        before_resolution(
            &mut state,
            swords,
            StackItemKind::Spell,
            &[Target::Object(lagrella)],
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            swords,
            zone_receipt(own, Zone::Exile, Zone::Battlefield),
        );
        assert_eq!(fit.objects.get(own).zone, Zone::Battlefield);
        assert_eq!(fit.objects.get(other).zone, Zone::Battlefield);
        assert!(fit.stack.iter().any(|item| item.source == lagrella));
        assert!(crossed.legend_pending_v1.as_ref().is_none_or(Vec::is_empty));
        assert!(!crossed.stack.iter().any(|item| item.source == lagrella));
    }

    #[test]
    fn quipu_draw_crossing_stops_before_the_second_draw_and_reposition() {
        let mut state = world();
        let braided = put(&mut state, P0, "Braided Net", Zone::Battlefield);
        let trail = put(&mut state, P0, "Candy Trail", Zone::Battlefield);
        put(&mut state, P0, "Clay-Fired Bricks", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 2;
        activate(&mut state, braided, 1);
        assert!(
            matches!(advance_until_decision(&mut state), Decision::ChooseCostTargets { candidates, .. }
            if candidates.contains(&trail))
        );
        step(&mut state, Action::ChooseCostTarget(trail)).unwrap();
        before_resolution(&mut state, braided, StackItemKind::ActivatedAbility, &[]);
        answer_and_advance(&mut state, Action::Pass);
        assert_eq!(state.objects.get(braided).v4.face_index, 1);

        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 4;
        activate(&mut state, braided, 2);
        before_resolution(&mut state, braided, StackItemKind::ActivatedAbility, &[]);
        let first = state.players[P0.index()].library[0];
        let ((fit, _), (crossed, (_, deferred))) = at_bound(
            &state,
            braided,
            |state| {
                deferred_sites_v1::take();
                let decision = answer_and_advance(state, Action::Pass);
                (decision, deferred_sites_v1::take())
            },
            |event| matches!(event, CommittedEvent::Draw { player: P0, object: Some(card) } if *card == first),
        );
        assert_eq!(
            fit.players[P0.index()].hand.len(),
            crossed.players[P0.index()].hand.len() + 1
        );
        assert_eq!(fit.players[P0.index()].library[2], braided);
        assert_eq!(crossed.objects.get(braided).zone, Zone::Battlefield);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("standard_cards_v1.rs")));
    }

    #[test]
    fn liliana_pile_crossing_stops_before_building_sacrifice_batch() {
        let mut state = world();
        let liliana = put(&mut state, P0, "Liliana of the Veil", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(liliana, Zone::Battlefield),
        );
        crate::planeswalker_v1::change_loyalty(&mut state, liliana, 3);
        let decoy = put(&mut state, P1, "Forest", Zone::Battlefield);
        let victims = [
            put(&mut state, P1, "Island", Zone::Battlefield),
            put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
        ];

        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, activatable_abilities, .. }
                if activatable_abilities.contains(&(liliana, 2))
        ));
        step(&mut state, Action::ActivateAbility(liliana, 2)).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Player(P1))
        ));
        step(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
        for _ in 0..2 {
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(state.stack.last().unwrap().source, liliana);
            step(&mut state, Action::Pass).unwrap();
        }
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets { player: P0, legal_targets, .. }
                if legal_targets.contains(&Target::Object(decoy))
        ));
        step(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(decoy)),
        )
        .unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets {
                player: P0,
                can_finish: true,
                ..
            }
        ));
        step(&mut state, Action::FinishEffectSelection).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectBoolean { player: P1, source, .. } if source == liliana
        ));

        let ((fit, (completed, _)), (crossed, (stopped, deferred))) = at_bound(
            &state,
            liliana,
            |state| {
                deferred_sites_v1::take();
                let decision = answer_and_advance(state, Action::ChooseEffectBoolean(false));
                (decision, deferred_sites_v1::take())
            },
            |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if victims.contains(object)),
        );
        assert!(matches!(completed, Decision::CastSpellOrPass { .. }));
        assert_eq!(stopped, bound_halt(liliana));
        assert!(
            !deferred.iter().any(|site| {
                site.rsplit_once(':')
                    .is_some_and(|(file, _)| file.ends_with("standard_cards_v1.rs"))
            }),
            "the sacrifice proposed its batch after crossing: {deferred:?}"
        );
        for victim in victims {
            assert_eq!(fit.objects.get(victim).zone, Zone::Graveyard);
            assert_eq!(crossed.objects.get(victim).zone, Zone::Battlefield);
        }
        assert_eq!(fit.objects.get(decoy).zone, Zone::Battlefield);
    }

    #[test]
    fn ephemerate_crossing_stops_before_rebound() {
        let mut state = world();
        let elf = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let ephemerate = put(&mut state, P0, "Ephemerate", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 1;
        cast(&mut state, ephemerate);
        before_resolution(
            &mut state,
            ephemerate,
            StackItemKind::Spell,
            &[Target::Object(elf)],
        );
        for (from, to) in [
            (Zone::Battlefield, Zone::Exile),
            (Zone::Exile, Zone::Battlefield),
        ] {
            let (fit, crossed) = resolve_at_bound(&state, ephemerate, zone_receipt(elf, from, to));
            assert_eq!(fit.objects.get(elf).zone, Zone::Battlefield);
            assert_eq!(fit.objects.get(ephemerate).zone, Zone::Exile);
            assert_eq!(crossed.objects.get(elf).zone, to);
            assert!(crossed
                .eternal_v1
                .as_ref()
                .is_none_or(|eternal| eternal.e6a.rebounding_spells.is_empty()));
        }
    }

    #[test]
    fn unlicensed_hearse_crossing_stops_before_exile_custody() {
        let mut state = world();
        let hearse = put(&mut state, P0, "Unlicensed Hearse", Zone::Battlefield);
        let targets = [
            put(&mut state, P1, "Forest", Zone::Graveyard),
            put(&mut state, P1, "Island", Zone::Graveyard),
        ];
        activate(&mut state, hearse, 0);
        before_resolution(
            &mut state,
            hearse,
            StackItemKind::ActivatedAbility,
            &targets.map(Target::Object),
        );
        let (fit, crossed) = resolve_at_bound(&state, hearse, |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Graveyard, to: Zone::Exile, .. }
                if targets.contains(object))
        });
        assert_eq!(fit.eternal_v1.as_ref().unwrap().s1o.hearse_exiles.len(), 2);
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.s1o.hearse_exiles.is_empty()));
    }

    #[test]
    fn chandra_impulse_crossing_stops_before_installing_exile_permissions() {
        let mut state = world();
        let chandra = put(&mut state, P0, "Chandra, Hope's Beacon", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(chandra, Zone::Battlefield),
        );
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
        state.players[P0.index()].library.rotate_right(1);
        activate(&mut state, chandra, 1);
        before_resolution(&mut state, chandra, StackItemKind::ActivatedAbility, &[]);
        let (fit, crossed) = resolve_at_bound(
            &state,
            chandra,
            zone_receipt(bolt, Zone::Library, Zone::Exile),
        );
        let has_permission = |state: &GameState| {
            state
                .engine
                .exile_play_permissions
                .iter()
                .any(|permission| permission.object == bolt)
        };
        assert!(has_permission(&fit));
        assert!(!has_permission(&crossed));
        assert_eq!(crossed.objects.get(bolt).zone, Zone::Exile);
    }

    #[test]
    fn serum_powder_draw_crossing_keeps_the_opening_checkpoint() {
        let powder = card_def::card_id_by_name("Serum Powder").unwrap();
        let island = card_def::card_id_by_name("Island").unwrap();
        let mut state = crate::rl::build_deck_pair_state_with_starting_player_v1(
            7,
            &[powder; 40],
            &[island; 40],
            P0,
        )
        .unwrap();
        crate::london_mulligan_v1::enable_london_mulligans_v1(&mut state).unwrap();
        let Decision::ChooseEffectOption {
            player: P0,
            source,
            option_count: 2,
        } = advance_until_decision(&mut state)
        else {
            panic!("the fixture must issue the Serum Powder offer");
        };
        let old_pregame = state.london_mulligans_v1.clone();
        let first_draw = state.players[P0.index()].library[0];
        let ((fit, completed), (crossed, stopped)) = at_bound(
            &state,
            source,
            |state| answer_and_advance(state, Action::ChooseEffectOption(1)),
            |event| matches!(event, CommittedEvent::Draw { player: P0, object: Some(object) } if *object == first_draw),
        );
        assert!(matches!(
            completed,
            Decision::ChooseEffectOption { player: P0, .. }
        ));
        assert_eq!(stopped, bound_halt(source));
        assert_eq!(fit.players[P0.index()].hand.len(), 7);
        assert_eq!(crossed.players[P0.index()].hand, [first_draw]);
        assert_eq!(crossed.london_mulligans_v1, old_pregame);
        let first_exiled = state.players[P0.index()].hand[0];
        let (_, (crossed, _)) = at_bound(
            &state,
            source,
            |state| answer_and_advance(state, Action::ChooseEffectOption(1)),
            zone_receipt(first_exiled, Zone::Hand, Zone::Exile),
        );
        assert_eq!(crossed.london_mulligans_v1, old_pregame);
        assert_eq!(crossed.objects.get(first_draw).zone, Zone::Library);
    }

    #[test]
    fn amped_raptor_crossing_does_not_scan_the_next_library_card() {
        let mut state = world();
        let first = state.players[P0.index()].library[0];
        let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Library);
        state.players[P0.index()].library.rotate_right(1);
        state.players[P0.index()].library.swap(0, 1);
        let raptor = put(&mut state, P0, "Amped Raptor", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 1;
        cast(&mut state, raptor);
        before_resolution(&mut state, raptor, StackItemKind::TriggeredAbility, &[]);
        let ((fit, _), (crossed, (stopped, deferred))) = at_bound(
            &state,
            raptor,
            |state| {
                deferred_sites_v1::take();
                let decision = answer_and_advance(state, Action::Pass);
                (decision, deferred_sites_v1::take())
            },
            zone_receipt(first, Zone::Library, Zone::Exile),
        );
        assert_eq!(stopped, bound_halt(raptor));
        assert_eq!(fit.objects.get(bolt).zone, Zone::Exile);
        assert_eq!(crossed.objects.get(bolt).zone, Zone::Library);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("eternal_legacy_e5b_v1.rs")));
    }

    #[test]
    fn canoptek_exile_and_token_crossings_stop_before_later_work() {
        let mut state = world();
        let cards = [
            put(&mut state, P1, "Island", Zone::Graveyard),
            put(&mut state, P1, "Forest", Zone::Graveyard),
        ];
        let swarm = put(&mut state, P0, "Canoptek Scarab Swarm", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 4;
        cast(&mut state, swarm);
        before_resolution(
            &mut state,
            swarm,
            StackItemKind::TriggeredAbility,
            &[Target::Player(P1)],
        );
        let token_def = card_def::card_id_by_name("Insect Artifact Token").unwrap();
        let is_token = |event: &CommittedEvent| {
            matches!(event, CommittedEvent::CreateToken { token_def: token, controller: P0, .. }
                if *token == token_def)
        };
        let token_count = |state: &GameState| {
            state
                .engine
                .event_history
                .iter()
                .filter(|event| is_token(event))
                .count()
        };
        let (fit, exile_crossed) = resolve_at_bound(&state, swarm, |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Graveyard, to: Zone::Exile, .. }
                if cards.contains(object))
        });
        let (_, token_crossed) = resolve_at_bound(&state, swarm, is_token);
        assert_eq!(token_count(&fit), 2);
        assert_eq!(token_count(&exile_crossed), 0);
        assert_eq!(token_count(&token_crossed), 1);
    }

    #[test]
    fn chandra_damage_crossing_stops_before_the_second_target() {
        let mut state = world();
        let chandra = put(&mut state, P0, "Chandra, Hope's Beacon", Zone::Hand);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(chandra, Zone::Battlefield),
        );
        let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        activate(&mut state, chandra, 2);
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectOption {
                option_count: 6,
                ..
            }
        ));
        step(&mut state, Action::ChooseEffectOption(3)).unwrap();
        before_resolution(
            &mut state,
            chandra,
            StackItemKind::ActivatedAbility,
            &[Target::Player(P1), Target::Object(elf)],
        );
        let ((fit, _), (crossed, (stopped, deferred))) = at_bound(
            &state,
            chandra,
            |state| {
                deferred_sites_v1::take();
                let decision = answer_and_advance(state, Action::Pass);
                (decision, deferred_sites_v1::take())
            },
            |event| matches!(event, CommittedEvent::Damage { source, target: Target::Player(P1), amount: 3 } if *source == chandra),
        );
        assert_eq!(stopped, bound_halt(chandra));
        assert_eq!(fit.objects.get(elf).zone, Zone::Graveyard);
        assert_eq!(crossed.objects.get(elf).zone, Zone::Battlefield);
        assert_eq!(crossed.objects.get(elf).damage, 0);
        assert!(!deferred
            .iter()
            .any(|site| site.contains("standard_cards_v1.rs")));
    }

    #[test]
    fn bankbuster_crossing_stops_before_creating_the_pilot() {
        let mut state = world();
        let bankbuster = put(&mut state, P0, "Reckoner Bankbuster", Zone::Battlefield);
        state.objects.get_mut(bankbuster).counters.charge = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        activate(&mut state, bankbuster, 0);
        before_resolution(&mut state, bankbuster, StackItemKind::ActivatedAbility, &[]);
        let treasure = card_def::card_id_by_name("Treasure Token").unwrap();
        let pilot = card_def::card_id_by_name("Pilot Token").unwrap();
        let has_pilot = |state: &GameState| {
            state.players[P0.index()]
                .battlefield
                .iter()
                .any(|&object| state.objects.get(object).card_def == pilot)
        };
        let (fit, crossed) = resolve_at_bound(
            &state,
            bankbuster,
            |event| matches!(event, CommittedEvent::CreateToken { token_def, controller: P0, .. } if *token_def == treasure),
        );
        assert!(has_pilot(&fit));
        assert!(!has_pilot(&crossed));
    }

    #[test]
    fn eowyn_crossing_stops_before_granting_protection() {
        let mut state = world();
        let eowyn = put(&mut state, P0, "Eowyn, Fearless Knight", Zone::Hand);
        let angler = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
        let mana = &mut state.players[P0.index()].mana_pool;
        mana[ManaColor::W.pool_index()] = 1;
        mana[ManaColor::R.pool_index()] = 1;
        mana[ManaColor::C.pool_index()] = 2;
        cast(&mut state, eowyn);
        before_resolution(&mut state, eowyn, StackItemKind::Spell, &[]);
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(angler))
        ));
        step(&mut state, Action::ChooseTarget(Target::Object(angler))).unwrap();
        before_resolution(&mut state, eowyn, StackItemKind::TriggeredAbility, &[]);
        let (fit, crossed) = resolve_at_bound(
            &state,
            eowyn,
            zone_receipt(angler, Zone::Battlefield, Zone::Exile),
        );
        let mask =
            |state: &GameState| crate::eternal_legacy_e9a_v1::protection_record_mask(state, eowyn);
        assert_ne!(mask(&fit), 0);
        assert_eq!(mask(&crossed), 0);
    }

    #[test]
    fn from_the_ashes_crossing_stops_before_counting_destroyed_lands() {
        let mut state = world();
        let tomb = put(&mut state, P0, "Ancient Tomb", Zone::Battlefield);
        let ashes = put(&mut state, P0, "From the Ashes", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        cast(&mut state, ashes);
        before_resolution(&mut state, ashes, StackItemKind::Spell, &[]);
        let ((fit, completed), (_, stopped)) = at_bound(
            &state,
            ashes,
            |state| answer_and_advance(state, Action::Pass),
            zone_receipt(tomb, Zone::Battlefield, Zone::Graveyard),
        );
        assert!(matches!(
            completed,
            Decision::ChooseEffectOption { player: P0, .. }
        ));
        assert_eq!(fit.objects.get(tomb).zone, Zone::Graveyard);
        assert_eq!(stopped, bound_halt(ashes));
    }

    #[test]
    fn decree_of_pain_crossing_stops_before_counting_destroyed_creatures() {
        let mut state = world();
        let victim = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let decree = put(&mut state, P0, "Decree of Pain", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 2;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 6;
        cast(&mut state, decree);
        before_resolution(&mut state, decree, StackItemKind::Spell, &[]);
        let (fit, crossed) = resolve_at_bound(
            &state,
            decree,
            zone_receipt(victim, Zone::Battlefield, Zone::Graveyard),
        );
        assert_eq!(fit.players[P0.index()].hand.len(), 1);
        assert!(crossed.players[P0.index()].hand.is_empty());
        put(&mut state, P0, "Golgari Thug", Zone::Graveyard);
        advance_until_decision(&mut state);
        let (_, crossed) = resolve_at_bound(&state, decree, |event| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(journal.as_ref(), crate::eternal_cards_v1::owned_draws_v1::JournalV1::DrawInputBatchV1 { .. }))
        });
        assert_eq!(crossed.objects.get(victim).zone, Zone::Battlefield);
    }

    #[test]
    fn terminus_crossing_stops_before_the_next_owners_roster() {
        let mut state = world();
        let first = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let second = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let terminus = put(&mut state, P0, "Terminus", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 2;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 4;
        cast(&mut state, terminus);
        before_resolution(&mut state, terminus, StackItemKind::Spell, &[]);
        let (fit, crossed) = resolve_at_bound(
            &state,
            terminus,
            zone_receipt(first, Zone::Battlefield, Zone::Library),
        );
        assert_eq!(fit.objects.get(second).zone, Zone::Library);
        assert_eq!(crossed.objects.get(second).zone, Zone::Battlefield);
    }

    #[test]
    fn first_spell_receipt_crossing_stops_eternal_observer_dispatch() {
        let island = card_def::card_id_by_name("Island").unwrap();
        let mut left = [island; 20];
        let mut right = [island; 20];
        left[0] = card_def::card_id_by_name("Amped Raptor").unwrap();
        right[0] = card_def::card_id_by_name("Chancellor of the Annex").unwrap();
        let mut state = GameState::new_from_libraries(&left, &right, crate::rl::card_name, 17);
        for _ in 0..7 {
            for player in [P0, P1] {
                event::propose_and_commit(&mut state, ProposedEvent::draw(player));
            }
        }
        crate::eternal_opening_v1::enable_eternal_opening_v1(&mut state).unwrap();
        for player in [P0, P1] {
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::ChooseLondonMulligan { player: chooser, .. } if chooser == player
            ));
            step(&mut state, Action::ChooseLondonMulligan { mulligan: false }).unwrap();
        }
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEternalOpeningV1 { player: P0, .. }
        ));
        step(&mut state, Action::FinishEffectSelection).unwrap();
        let chancellor = state.players[P1.index()].hand[0];
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEternalOpeningV1 { player: P1, legal_cards }
                if legal_cards.contains(&chancellor)
        ));
        step(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(chancellor)),
        )
        .unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEternalOpeningV1 { player: P1, .. }
        ));
        step(&mut state, Action::FinishEffectSelection).unwrap();
        state.step = Step::Main1;
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 1;
        let raptor = state.players[P0.index()].hand[0];
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, castable_spells, .. }
                if castable_spells.contains(&raptor)
        ));
        let ((fit, _), (crossed, stopped)) = at_bound(
            &state,
            raptor,
            |state| answer_and_advance(state, Action::CastSpell(raptor)),
            |event| {
                matches!(
                    event,
                    CommittedEvent::EternalOpeningV1 {
                        record: crate::eternal_opening_v1::RecordV1::FirstSpellProcessed { .. }
                    }
                )
            },
        );
        let hand_cast = |state: &GameState| {
            state.eternal_v1.as_ref().is_some_and(|eternal| {
                eternal
                    .e5b
                    .hand_casts
                    .iter()
                    .any(|cast| cast.object == raptor)
            })
        };
        assert!(hand_cast(&fit));
        assert!(!hand_cast(&crossed));
        assert_eq!(stopped, bound_halt(raptor));
    }

    #[test]
    fn mana_short_crossing_stops_before_emptying_the_mana_pool() {
        let mut state = world();
        let lands = [
            put(&mut state, P1, "Island", Zone::Battlefield),
            put(&mut state, P1, "Forest", Zone::Battlefield),
        ];
        state.players[P1.index()].mana_pool[ManaColor::G.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 1;
        let short = put(&mut state, P0, "Mana Short", Zone::Hand);
        cast(&mut state, short);
        before_resolution(
            &mut state,
            short,
            StackItemKind::Spell,
            &[Target::Player(P1)],
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            short,
            |event| matches!(event, CommittedEvent::Tap { object } if lands.contains(object)),
        );
        assert_eq!(fit.players[P1.index()].mana_pool, [0; 6]);
        assert_eq!(
            crossed.players[P1.index()].mana_pool,
            state.players[P1.index()].mana_pool
        );
        assert!(!crossed.objects.get(lands[1]).tapped);
    }

    #[test]
    fn serial_token_creation_stops_after_the_crossing_token() {
        for (name, colors, generic, token, count) in [
            ("Siege-Gang Commander", [0, 2, 0], 3, "Goblin Token", 3),
            ("Deranged Hermit", [0, 0, 2], 3, "Squirrel Token", 4),
            ("Overencumbered", [1, 0, 0], 1, "Clue Token", 3),
        ] {
            let mut state = world();
            let source = put(&mut state, P0, name, Zone::Hand);
            let mana = &mut state.players[P0.index()].mana_pool;
            for (color, amount) in [ManaColor::W, ManaColor::R, ManaColor::G]
                .into_iter()
                .zip(colors)
            {
                mana[color.pool_index()] = amount;
            }
            mana[ManaColor::C.pool_index()] = generic;
            cast(&mut state, source);
            let targets = if name == "Overencumbered" {
                vec![Target::Player(P1)]
            } else {
                Vec::new()
            };
            before_resolution(
                &mut state,
                source,
                StackItemKind::TriggeredAbility,
                &targets,
            );
            let first = card_def::card_id_by_name(token).unwrap();
            let creates = |event: &CommittedEvent| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == first);
            let (fit, crossed) = resolve_at_bound(&state, source, creates);
            let created = |state: &GameState| {
                state
                    .engine
                    .event_history
                    .iter()
                    .filter(|event| matches!(event, CommittedEvent::CreateToken { .. }))
                    .count()
            };
            assert_eq!(created(&fit), count, "{name}");
            assert_eq!(created(&crossed), 1, "{name}");
        }
    }

    /// The owner's view of the library before a stopped move survives it:
    /// each known card keeps its incarnation at its (possibly shifted) place.
    fn library_view_kept(before: &GameState, after: &GameState, owner: PlayerId) {
        let known = before.known_library_cards(owner, owner);
        assert!(!known.is_empty());
        for entry in known {
            let kept = after
                .known_library_cards(owner, owner)
                .iter()
                .find(|kept| kept.object == entry.object)
                .expect("library knowledge survives the stopped move");
            assert_eq!(kept.zone_change_count, entry.zone_change_count);
            assert_eq!(
                after.players[owner.index()].library[kept.position as usize],
                entry.object
            );
        }
    }

    /// The exact fit shuffled: it drew randomness past `before` and left the
    /// owner no position knowledge.
    fn shuffled(before: &GameState, fit: &GameState, owner: PlayerId) {
        assert!(before.legacy_rng().is_some());
        assert_ne!(fit.legacy_rng(), before.legacy_rng());
        assert!(fit.known_library_cards(owner, owner).is_empty());
    }

    fn moved_from(
        cards: &[ObjectId],
        from: Zone,
        to: Zone,
    ) -> impl Fn(&CommittedEvent) -> bool + '_ {
        move |event| {
            matches!(event, CommittedEvent::ZoneChange { object, from: start, to: end, .. }
                if *start == from && *end == to && cards.contains(object))
        }
    }

    #[test]
    fn shuffle_gamble_stops_at_the_tutored_move_or_the_random_discard() {
        let mut state = world();
        let found = put(&mut state, P0, "Lightning Bolt", Zone::Library);
        let spare = put(&mut state, P0, "Forest", Zone::Hand);
        let gamble = put(&mut state, P0, "Gamble", Zone::Hand);
        state.reveal_library_top(P0, P0, 2);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, gamble);
        before_resolution(&mut state, gamble, StackItemKind::Spell, &[]);
        let pick = Target::Object(found);
        assert!(matches!(
            answer_and_advance(&mut state, Action::Pass),
            Decision::ChooseEffectTargets { player: P0, legal_targets, min_targets: 1, max_targets: 1, .. }
                if legal_targets.contains(&pick)
        ));
        let answer =
            move |s: &mut GameState| answer_and_advance(s, Action::ChooseEffectTarget(pick));
        let ((fit, completed), (tutored, halt)) = at_bound(
            &state,
            gamble,
            answer,
            zone_receipt(found, Zone::Library, Zone::Hand),
        );
        assert_eq!(halt, bound_halt(gamble));
        // Stopped at the tutor: both cards in hand, the found one still
        // hidden from the opponent, and nothing chosen at random.
        for card in [found, spare] {
            assert_eq!(tutored.objects.get(card).zone, Zone::Hand);
        }
        assert!(tutored.players[P0.index()].graveyard.is_empty());
        assert_eq!(
            tutored.known_hand_cards(P1, P0),
            state.known_hand_cards(P1, P0)
        );
        assert_eq!(tutored.legacy_rng(), state.legacy_rng());
        library_view_kept(&state, &tutored, P0);

        // The random discard selects once from the tutored hand.
        let mut selected = tutored.clone();
        let chosen = selected.random_hand_card_v1(P0).unwrap().unwrap();
        assert_ne!(selected.legacy_rng(), state.legacy_rng());
        let ((_, _), (discarded, halt)) = at_bound(
            &state,
            gamble,
            answer,
            moved_from(&[found, spare], Zone::Hand, Zone::Graveyard),
        );
        assert_eq!(halt, bound_halt(gamble));
        assert_eq!(discarded.players[P0.index()].graveyard, vec![chosen]);
        assert_eq!(discarded.legacy_rng(), selected.legacy_rng());
        library_view_kept(&state, &discarded, P0);

        assert!(
            matches!(completed, Decision::CastSpellOrPass { .. }),
            "{completed:?}"
        );
        assert_eq!(fit.objects.get(chosen).zone, Zone::Graveyard);
        assert_eq!(fit.players[P0.index()].hand.len(), 1);
        assert_eq!(fit.objects.get(gamble).zone, Zone::Graveyard);
        shuffled(&selected, &fit, P0);
    }

    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn shuffle_blocked_gamble_stops_at_the_random_discard() {
        let mut state = world();
        let ashiok = put(&mut state, P1, "Ashiok, Dream Render", Zone::Battlefield);
        crate::planeswalker_v1::after_zone_change(&mut state, ashiok, None);
        assert_eq!(crate::planeswalker_v1::loyalty(&state, ashiok), Some(5));
        let spares = [
            put(&mut state, P0, "Forest", Zone::Hand),
            put(&mut state, P0, "Mountain", Zone::Hand),
        ];
        let gamble = put(&mut state, P0, "Gamble", Zone::Hand);
        state.reveal_library_top(P0, P0, 2);
        state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        cast(&mut state, gamble);
        before_resolution(&mut state, gamble, StackItemKind::Spell, &[]);
        let mut selected = state.clone();
        let chosen = selected.random_hand_card_v1(P0).unwrap().unwrap();
        assert_ne!(selected.legacy_rng(), state.legacy_rng());
        let (fit, discarded) = resolve_at_bound(
            &state,
            gamble,
            moved_from(&spares, Zone::Hand, Zone::Graveyard),
        );
        assert_eq!(discarded.players[P0.index()].graveyard, vec![chosen]);
        assert_eq!(discarded.legacy_rng(), selected.legacy_rng());
        library_view_kept(&state, &discarded, P0);
        assert_eq!(fit.objects.get(chosen).zone, Zone::Graveyard);
        assert_eq!(fit.players[P0.index()].library.len(), 8, "nothing found");
        shuffled(&selected, &fit, P0);
    }

    #[test]
    fn shuffle_deglamer_stops_at_the_public_insert_before_shuffling() {
        let mut state = world();
        let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let spell = put(&mut state, P0, "Deglamer", Zone::Hand);
        state.reveal_library_top(P1, P1, 2);
        state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 2;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Object(ring)],
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            spell,
            zone_receipt(ring, Zone::Battlefield, Zone::Library),
        );
        assert_eq!(crossed.players[P1.index()].library.first(), Some(&ring));
        for observer in [P0, P1] {
            assert!(crossed
                .known_library_cards(observer, P1)
                .iter()
                .any(|entry| entry.object == ring && entry.position == 0));
        }
        assert_eq!(crossed.legacy_rng(), state.legacy_rng());
        library_view_kept(&state, &crossed, P1);
        assert_eq!(fit.players[P1.index()].library.len(), 9);
        assert!(fit.known_library_cards(P0, P1).is_empty());
        shuffled(&state, &fit, P1);
    }

    #[test]
    fn shuffle_gaeas_blessing_trigger_stops_at_the_graveyard_batch() {
        let mut state = world();
        let mut batch = vec![
            put(&mut state, P0, "Forest", Zone::Graveyard),
            put(&mut state, P0, "Llanowar Elves", Zone::Graveyard),
        ];
        let blessing = put(&mut state, P0, "Gaea's Blessing", Zone::Library);
        batch.push(blessing);
        state.reveal_library_top(P0, P0, 2);
        crate::event::propose_and_commit(
            &mut state,
            crate::event::ProposedEvent::zone_change(blessing, Zone::Graveyard),
        );
        before_resolution(&mut state, blessing, StackItemKind::TriggeredAbility, &[]);
        let (fit, crossed) = resolve_at_bound(
            &state,
            blessing,
            moved_from(&batch, Zone::Graveyard, Zone::Library),
        );
        assert_eq!(crossed.legacy_rng(), state.legacy_rng());
        library_view_kept(&state, &crossed, P0);
        assert!(fit.players[P0.index()].graveyard.is_empty());
        assert_eq!(fit.players[P0.index()].library.len(), 11);
        shuffled(&state, &fit, P0);
    }

    #[test]
    fn shuffle_target_cards_stop_at_the_batch_for_blessing_and_reclamation() {
        for (name, chosen, draws) in [("Gaea's Blessing", 3, 1), ("Krosan Reclamation", 2, 0)] {
            let mut state = world();
            let cards = [
                put(&mut state, P0, "Forest", Zone::Graveyard),
                put(&mut state, P0, "Mountain", Zone::Graveyard),
                put(&mut state, P0, "Llanowar Elves", Zone::Graveyard),
                put(&mut state, P0, "Lightning Bolt", Zone::Graveyard),
            ];
            let spell = put(&mut state, P0, name, Zone::Hand);
            state.reveal_library_top(P0, P0, 2);
            state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 2;
            cast(&mut state, spell);
            let targets = std::iter::once(Target::Player(P0))
                .chain(cards[..chosen].iter().map(|&card| Target::Object(card)))
                .collect::<Vec<_>>();
            before_resolution(&mut state, spell, StackItemKind::Spell, &targets);
            let (fit, crossed) = resolve_at_bound(
                &state,
                spell,
                moved_from(&cards[..chosen], Zone::Graveyard, Zone::Library),
            );
            assert!(crossed.players[P0.index()].hand.is_empty(), "{name}");
            assert_eq!(crossed.legacy_rng(), state.legacy_rng(), "{name}");
            library_view_kept(&state, &crossed, P0);
            for &card in &cards[chosen..] {
                assert_eq!(fit.objects.get(card).zone, Zone::Graveyard, "{name}");
            }
            assert_eq!(
                fit.players[P0.index()].library.len(),
                8 + chosen - draws,
                "{name}"
            );
            assert_eq!(fit.players[P0.index()].hand.len(), draws, "{name}");
            shuffled(&state, &fit, P0);
        }
    }

    /// An extraction of an opposing Llanowar Elves, with copies in its
    /// owner's graveyard (the target first), hand and library bottom, at the
    /// spell's resolution.
    fn extraction_ready(name: &str) -> (GameState, ObjectId, [ObjectId; 4]) {
        let mut state = world();
        let copies = [
            put(&mut state, P1, "Llanowar Elves", Zone::Graveyard),
            put(&mut state, P1, "Llanowar Elves", Zone::Graveyard),
            put(&mut state, P1, "Llanowar Elves", Zone::Hand),
            put(&mut state, P1, "Llanowar Elves", Zone::Library),
        ];
        state.reveal_library_top(P1, P1, 2);
        let spell = put(&mut state, P0, name, Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 1;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Object(copies[0])],
        );
        (state, spell, copies)
    }

    /// Answers `action` and expects the caster's optional search over
    /// `offered`, in roster order, of at most `max` cards.
    fn extraction_search(state: &mut GameState, action: Action, offered: &[ObjectId], max: u16) {
        let offered = offered
            .iter()
            .map(|&card| Target::Object(card))
            .collect::<Vec<_>>();
        assert!(matches!(
            answer_and_advance(state, action),
            Decision::ChooseEffectTargets { player: P0, legal_targets, min_targets: 0, max_targets, .. }
                if legal_targets == offered && max_targets == max
        ));
    }

    #[test]
    fn shuffle_surgical_extraction_stops_at_the_exile_batch() {
        let (mut state, spell, copies) = extraction_ready("Surgical Extraction");
        // Every copy is optional; the second graveyard copy stays.
        extraction_search(&mut state, Action::Pass, &copies, 4);
        let pick = |card| Action::ChooseEffectTarget(Target::Object(card));
        extraction_search(&mut state, pick(copies[0]), &copies[1..], 4);
        extraction_search(&mut state, pick(copies[2]), &[copies[1], copies[3]], 4);
        extraction_search(&mut state, pick(copies[3]), &[copies[1]], 4);
        let exiled = [copies[0], copies[2], copies[3]];
        let ((fit, completed), (crossed, halt)) = at_bound(
            &state,
            spell,
            |s| answer_and_advance(s, Action::FinishEffectSelection),
            moved_from(&exiled, Zone::Graveyard, Zone::Exile),
        );
        assert_eq!(halt, bound_halt(spell));
        assert_eq!(crossed.objects.get(copies[1]).zone, Zone::Graveyard);
        assert_eq!(crossed.legacy_rng(), state.legacy_rng());
        library_view_kept(&state, &crossed, P1);
        assert!(
            matches!(completed, Decision::CastSpellOrPass { .. }),
            "{completed:?}"
        );
        for card in exiled {
            assert_eq!(fit.objects.get(card).zone, Zone::Exile);
        }
        assert_eq!(fit.objects.get(copies[1]).zone, Zone::Graveyard);
        shuffled(&state, &fit, P1);
    }

    #[test]
    fn shuffle_extirpate_stops_at_the_exile_batch() {
        let (mut state, spell, copies) = extraction_ready("Extirpate");
        // Graveyard copies are mandatory; the last optional pick completes
        // the search at its maximum.
        extraction_search(&mut state, Action::Pass, &copies[2..], 2);
        extraction_search(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(copies[2])),
            &copies[3..],
            2,
        );
        let last = Target::Object(copies[3]);
        let ((fit, completed), (crossed, halt)) = at_bound(
            &state,
            spell,
            |s| answer_and_advance(s, Action::ChooseEffectTarget(last)),
            moved_from(&copies[..2], Zone::Graveyard, Zone::Exile),
        );
        assert_eq!(halt, bound_halt(spell));
        assert_eq!(crossed.legacy_rng(), state.legacy_rng());
        library_view_kept(&state, &crossed, P1);
        assert!(
            matches!(completed, Decision::CastSpellOrPass { .. }),
            "{completed:?}"
        );
        for card in copies {
            assert_eq!(fit.objects.get(card).zone, Zone::Exile);
        }
        shuffled(&state, &fit, P1);
    }

    #[test]
    fn sideboard_debt_to_the_deathless_stops_at_the_life_loss_before_the_gain() {
        let mut state = world();
        let spell = put(&mut state, P0, "Debt to the Deathless", Zone::Hand);
        let mana = &mut state.players[P0.index()].mana_pool;
        mana[ManaColor::W.pool_index()] = 2;
        mana[ManaColor::B.pool_index()] = 2;
        mana[ManaColor::C.pool_index()] = 2;
        cast(&mut state, spell);
        // X is the index of the chosen option.
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectOption { option_count, .. } if option_count > 2
        ));
        step(&mut state, Action::ChooseEffectOption(2)).unwrap();
        before_resolution(&mut state, spell, StackItemKind::Spell, &[]);
        let ((fit, _), (crossed, (halt, deferred))) = at_bound(
            &state,
            spell,
            |s| trace_deferrals(s, Action::Pass),
            |event| {
                matches!(
                    event,
                    CommittedEvent::LifeLoss {
                        player: P1,
                        amount: 4
                    }
                )
            },
        );
        assert_eq!(halt, bound_halt(spell));
        let life = |branch: &GameState, player: PlayerId| branch.players[player.index()].life;
        for branch in [&fit, &crossed] {
            assert_eq!(life(branch, P1), life(&state, P1) - 4);
        }
        assert_eq!(life(&fit, P0), life(&state, P0) + 4);
        assert_eq!(life(&crossed, P0), life(&state, P0));
        // Neither the loss nor a gain behind it deferred the crossing.
        assert!(
            !deferred
                .iter()
                .any(|site| site.contains("eternal_sideboard_s1b_v1.rs")),
            "the spell went on after its crossing: {deferred:?}"
        );
    }

    #[test]
    fn sideboard_last_breath_stops_at_the_exile_before_the_life_gain() {
        let mut state = world();
        let target = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let spell = put(&mut state, P0, "Last Breath", Zone::Hand);
        let mana = &mut state.players[P0.index()].mana_pool;
        mana[ManaColor::W.pool_index()] = 1;
        mana[ManaColor::C.pool_index()] = 1;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Object(target)],
        );
        let ((fit, _), (crossed, (halt, deferred))) = at_bound(
            &state,
            spell,
            |s| trace_deferrals(s, Action::Pass),
            zone_receipt(target, Zone::Battlefield, Zone::Exile),
        );
        assert_eq!(halt, bound_halt(spell));
        for branch in [&fit, &crossed] {
            assert_eq!(branch.objects.get(target).zone, Zone::Exile);
        }
        // Its controller gains the life.
        assert_eq!(
            fit.players[P1.index()].life,
            state.players[P1.index()].life + 4
        );
        assert_eq!(
            crossed.players[P1.index()].life,
            state.players[P1.index()].life
        );
        // Neither the exile nor a gain behind it deferred the crossing.
        assert!(
            !deferred
                .iter()
                .any(|site| site.contains("eternal_sideboard_s1d_v1.rs")),
            "the spell went on after its crossing: {deferred:?}"
        );
    }

    #[test]
    fn sideboard_return_to_dust_stops_at_the_first_exile_before_the_second_choice() {
        use crate::effect::{EffectContinuation, EffectFrame, PlayerRef};
        use crate::eternal_cards_v1::{e3, EternalOpV1};
        use crate::eternal_sideboard_s1d_v1::S1dOpV1;
        use crate::standard_cards_v1::StandardOpV1;

        let mut state = world();
        let first = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let second = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
        let spell = put(&mut state, P0, "Return to Dust", Zone::Hand);
        let mana = &mut state.players[P0.index()].mana_pool;
        mana[ManaColor::W.pool_index()] = 2;
        mana[ManaColor::C.pool_index()] = 2;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Object(first), Target::Object(second)],
        );
        // Ordinary play exiles the first target and offers the second at the
        // path the spell's program runs at.
        let mut played = state.clone();
        assert!(matches!(
            answer_and_advance(&mut played, Action::Pass),
            Decision::ChooseEffectOption {
                player: P0,
                option_count: 2,
                ..
            }
        ));
        assert_eq!(played.objects.get(first).zone, Zone::Exile);
        assert_eq!(played.objects.get(second).zone, Zone::Battlefield);
        let offered = played.engine.pending_effect.take().unwrap();
        let path = offered.choice.as_ref().unwrap().structural_path().to_vec();
        // Hold the spell's continuation so the driver cannot drop its frames on halt.
        let item = state.stack.pop().unwrap();
        let ctx = resolution_exec_ctx_v1(&state, &item, None, Vec::new());
        let op = EternalOpV1::S1dV1(S1dOpV1::ReturnToDustV1);
        let ((fit, (done, frames)), (crossed, (stopped, late))) = at_bound(
            &state,
            spell,
            |s| {
                let mut pending = EffectContinuation {
                    resolving_item: item.clone(),
                    ctx: ctx.clone(),
                    frames: Vec::new(),
                    choice: None,
                    answered_choice_guard: None,
                };
                let result = e3::drive(s, &mut pending, &op, path.clone());
                (result, pending.frames)
            },
            zone_receipt(first, Zone::Battlefield, Zone::Exile),
        );
        assert_eq!(done, Ok(false));
        assert_eq!(
            frames,
            vec![EffectFrame::Program {
                op: EffectOp::Choice {
                    controller: PlayerRef::Controller,
                    options: vec![
                        EffectOp::Sequence(Vec::new()),
                        EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::S1dV1(
                            S1dOpV1::ExileSecondTargetV1
                        ))),
                    ],
                },
                path,
            }]
        );
        assert!(stopped.is_err());
        assert!(late.is_empty());
        for branch in [&fit, &crossed] {
            assert_eq!(branch.objects.get(first).zone, Zone::Exile);
            assert_eq!(branch.objects.get(second).zone, Zone::Battlefield);
        }
    }

    #[test]
    fn sideboard_suspend_stops_at_the_exile_before_time_counters_and_tracking() {
        let mut state = world();
        let creature = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let spell = put(&mut state, P0, "Suspend", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 1;
        cast(&mut state, spell);
        before_resolution(
            &mut state,
            spell,
            StackItemKind::Spell,
            &[Target::Object(creature)],
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            spell,
            zone_receipt(creature, Zone::Battlefield, Zone::Exile),
        );
        for branch in [&fit, &crossed] {
            assert_eq!(branch.objects.get(creature).zone, Zone::Exile);
        }
        let link = ObjectLinkV4 {
            object: creature,
            zone_change_count: fit.objects.get(creature).zone_change_count,
        };
        assert_eq!(fit.objects.get(creature).v4.time_counters_v1, 2);
        assert_eq!(fit.eternal_v1.as_ref().unwrap().e7a.suspended, [link]);
        assert_eq!(crossed.objects.get(creature).v4.time_counters_v1, 0);
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.e7a.suspended.is_empty()));
    }

    #[test]
    fn sideboard_overencumbered_stops_at_the_entry_before_recording_its_player() {
        let mut state = world();
        let aura = put(&mut state, P0, "Overencumbered", Zone::Hand);
        let mana = &mut state.players[P0.index()].mana_pool;
        mana[ManaColor::W.pool_index()] = 1;
        mana[ManaColor::C.pool_index()] = 1;
        cast(&mut state, aura);
        before_resolution(
            &mut state,
            aura,
            StackItemKind::Spell,
            &[Target::Player(P1)],
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            aura,
            zone_receipt(aura, Zone::Stack, Zone::Battlefield),
        );
        for branch in [&fit, &crossed] {
            assert_eq!(branch.objects.get(aura).zone, Zone::Battlefield);
        }
        let host = ObjectLinkV4 {
            object: aura,
            zone_change_count: fit.objects.get(aura).zone_change_count,
        };
        assert_eq!(fit.eternal_v1.as_ref().unwrap().s1f.enchanted, [(host, P1)]);
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.s1f.enchanted.is_empty()));
    }

    #[test]
    fn sideboard_ghost_vacuum_stops_at_the_exile_before_recording_the_card() {
        let mut state = world();
        let vacuum = put(&mut state, P0, "Ghost Vacuum", Zone::Battlefield);
        let card = put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
        activate(&mut state, vacuum, 0);
        before_resolution(
            &mut state,
            vacuum,
            StackItemKind::ActivatedAbility,
            &[Target::Object(card)],
        );
        let (fit, crossed) = resolve_at_bound(
            &state,
            vacuum,
            zone_receipt(card, Zone::Graveyard, Zone::Exile),
        );
        for branch in [&fit, &crossed] {
            assert_eq!(branch.objects.get(card).zone, Zone::Exile);
        }
        let link = |object: ObjectId| ObjectLinkV4 {
            object,
            zone_change_count: fit.objects.get(object).zone_change_count,
        };
        assert_eq!(
            fit.eternal_v1.as_ref().unwrap().s1g.vacuum_exiles,
            [(link(vacuum), link(card))]
        );
        assert!(crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.s1g.vacuum_exiles.is_empty()));
    }
}
