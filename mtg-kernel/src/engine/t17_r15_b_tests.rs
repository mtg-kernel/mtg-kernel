use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::{put, ready_state};
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1, steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = ready_state();
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn start_at(state: &mut GameState, steps: u64) {
    state
        .engine
        .event_history
        .set_step_budget_v1(crate::event_history_v1::StepBudgetV1 {
            steps,
            ..Default::default()
        });
}

fn act(state: &mut GameState, action: Action) {
    issue_and_step_for_test(state, action).unwrap();
}

fn expect_halt(state: &mut GameState, source: ObjectId) {
    assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
    assert!(late_charges_v1::take().is_empty());
    assert!(late_writes_v1::take().is_empty());
    let history_len = state.engine.event_history.len();
    assert_eq!(
        advance_until_decision(state),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
    assert_eq!(state.engine.event_history.len(), history_len);
}

fn arm(state: &mut GameState, steps: u64) {
    start_at(state, steps);
    // These witnesses run the top item's resolution steps directly (see
    // `driver_context`), so the meter marks that resolution as
    // `resolve_top_of_stack` does.
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.resolving_source = state.stack.last().map(|item| item.source);
    state.engine.event_history.set_step_budget_v1(budget);
    late_charges_v1::take();
    late_writes_v1::take();
}

fn cast_untargeted_spell(state: &mut GameState, spell: ObjectId) {
    act(state, Action::CastSpell(spell));
    // The driver validates the pending cast and pays for it before priority.
    let decision = advance_until_decision(state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
    assert!(state.engine.pending_cast.is_none());
    let item = state.stack.last().unwrap();
    assert_eq!(item.kind, StackItemKind::Spell);
    assert_eq!(item.source, spell);
}

fn cast_brainstorm(state: &mut GameState) -> ObjectId {
    let spell = put(state, P0, "Brainstorm", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] += 1;
    cast_untargeted_spell(state, spell);
    spell
}

fn driver_context(state: &GameState) -> ExecCtx {
    let item = state.stack.last().unwrap();
    let niv = event::niv_damage_origin_for_resolving_item_v1(state, item);
    let legal = stack_target_legalities(item, state).unwrap();
    resolution_exec_ctx_v1(state, item, niv, copy_legal_targets_v1(state, item, &legal))
}

#[cfg(feature = "limited-fdn-fixtures")]
pub(crate) fn at_live_receipt(
    origin: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState),
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let start = origin.engine.event_history.len();
    let find = |state: &GameState| {
        state
            .engine
            .event_history
            .range_v2(start..)
            .iter()
            .position(&receipt)
            .map(|index| start + index)
    };
    let mut pilot = origin.clone();
    start_at(&mut pilot, 0);
    run(&mut pilot);
    let expected = find(&pilot).expect("the pilot must commit the selected receipt");
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost), "fixture cost: {cost}");
    assert_eq!(pilot.engine.halted, None);

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, pilot);

    for remaining in 0..cost {
        let mut crossed = origin.clone();
        arm(&mut crossed, STEP_BOUND_V1 - remaining);
        run(&mut crossed);
        if find(&crossed) == Some(expected) && steps_since_decision_v1(&crossed) > STEP_BOUND_V1 {
            let crossing_at = late_charges_v1::crossing_site();
            assert_eq!(
                crossed.engine.event_history.len(),
                expected + 1,
                "{crossing_at:?}"
            );
            assert!(crossed
                .engine
                .event_history
                .range_v2(start..)
                .iter()
                .eq(pilot
                    .engine
                    .event_history
                    .range_v2(start..expected + 1)
                    .iter()));
            expect_halt(&mut crossed, source);
            return (fit, crossed);
        }
    }
    panic!("the selected receipt never crossed");
}

#[test]
fn crossed_draw_attempt_does_not_dispatch_a_second_draw() {
    let mut origin = world();
    let first = put(&mut origin, P0, "Island", Zone::Library);
    let second = put(&mut origin, P0, "Forest", Zone::Library);
    cast_brainstorm(&mut origin);
    let ctx = driver_context(&origin);

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    event::propose_draw_attempt(&mut fit, ctx.controller);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.objects.get(first).zone, Zone::Hand);

    let mut crossed = origin;
    arm(&mut crossed, STEP_BOUND_V1);
    event::propose_draw_attempt(&mut crossed, ctx.controller);
    assert_eq!(crossed.objects.get(first).zone, Zone::Hand);
    let before = crossed.clone();
    event::propose_draw_attempt(&mut crossed, ctx.controller);
    assert_eq!(crossed.objects.get(second).zone, Zone::Library);
    assert_eq!(crossed, before);
    expect_halt(&mut crossed, ctx.source);
}

#[test]
fn an_empty_draw_instruction_still_stops_at_a_crossed_entry() {
    let mut origin = world();
    put(&mut origin, P0, "Island", Zone::Library);
    cast_brainstorm(&mut origin);
    let ctx = driver_context(&origin);

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    assert!(event::draw_instruction(&mut fit, ctx.controller, 1));
    assert!(event::draw_instruction(&mut fit, ctx.controller, 0));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    let mut crossed = origin;
    arm(&mut crossed, STEP_BOUND_V1);
    assert!(!event::draw_instruction(&mut crossed, ctx.controller, 1));
    let before = crossed.clone();
    assert!(!event::draw_instruction(&mut crossed, ctx.controller, 0));
    assert_eq!(crossed, before);
    expect_halt(&mut crossed, ctx.source);
}

#[test]
fn linked_batch_end_reports_crossing_even_without_a_local_runner() {
    let mut origin = world();
    put(&mut origin, P0, "Island", Zone::Library);
    cast_brainstorm(&mut origin);
    let ctx = driver_context(&origin);
    assert!(!crate::linked_aura_operation_v1::locally_owned(&origin));

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    event::propose_draw_attempt(&mut fit, ctx.controller);
    crate::linked_aura_operation_v1::end_batch(&mut fit).unwrap();
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);

    let mut crossed = origin;
    arm(&mut crossed, STEP_BOUND_V1);
    event::propose_draw_attempt(&mut crossed, ctx.controller);
    let before = crossed.clone();
    assert!(crate::linked_aura_operation_v1::end_batch(&mut crossed).is_err());
    assert_eq!(crossed, before);
    expect_halt(&mut crossed, ctx.source);
}

#[test]
fn commit_and_cast_observer_entries_stop_after_a_crossed_draw() {
    let mut origin = world();
    put(&mut origin, P0, "Island", Zone::Library);
    cast_brainstorm(&mut origin);
    let ctx = driver_context(&origin);

    let run = |scene: &mut GameState| {
        event::commit(scene, event::ProposedEvent::life_loss(P1, 1));
        event::log_spell_cast_with_targets(scene, ctx.source, ctx.controller, None);
    };
    let mut pilot = origin.clone();
    start_at(&mut pilot, 0);
    event::propose_draw_attempt(&mut pilot, ctx.controller);
    run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    event::propose_draw_attempt(&mut fit, ctx.controller);
    run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, pilot);
    assert_eq!(fit.players[P1.index()].life, 19);

    let mut crossed = origin;
    arm(&mut crossed, STEP_BOUND_V1);
    event::propose_draw_attempt(&mut crossed, ctx.controller);
    let before = crossed.clone();
    run(&mut crossed);
    assert_eq!(crossed, before);
    expect_halt(&mut crossed, ctx.source);
}

#[test]
fn temporary_boost_cannot_write_into_a_crossed_interval() {
    let mut origin = world();
    let creature = put(&mut origin, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut origin, P0, "Island", Zone::Library);
    cast_brainstorm(&mut origin);
    let ctx = driver_context(&origin);
    let binding = effect::EffectObjectBinding {
        object: creature,
        expected_zone: Zone::Battlefield,
        expected_zone_change_count: origin.objects.get(creature).zone_change_count,
    };

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    event::propose_draw_attempt(&mut fit, ctx.controller);
    effect::install_temporary_boost(&mut fit, binding, 1, 1, Keywords::NONE);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(effective_power(&fit, creature), 2);

    let mut crossed = origin;
    arm(&mut crossed, STEP_BOUND_V1);
    event::propose_draw_attempt(&mut crossed, ctx.controller);
    let before = crossed.clone();
    effect::install_temporary_boost(&mut crossed, binding, 1, 1, Keywords::NONE);
    assert_eq!(crossed, before);
    expect_halt(&mut crossed, ctx.source);
}

#[test]
fn native_collectors_report_a_crossed_entry_before_reading_the_batch() {
    type Collect = fn(
        &mut GameState,
        &[CommittedEvent],
    ) -> Result<Vec<crate::trigger::PendingTrigger>, String>;
    let collectors: [(&str, Collect); 9] = [
        ("Curator", effect::curator_v1::collect),
        ("copied token", event::collect_copied_token_end_step_v1),
        ("Sphinx of Forgotten Lore", effect::sphinx_lore_v1::collect),
        ("Kaito", effect::kaito_cunning_v75::collect),
        ("Greatwurm", effect::greatwurm_v1::collect),
        ("Lathril", event::collect_lathril_v1),
        (
            "Thousand-Year Storm",
            effect::thousand_year_storm_v1::collect,
        ),
        ("Sphinx's Tutelage", event::collect_tutelage_v1),
        ("Kykar", effect::kykar_v1::collect),
    ];

    let mut state = world();
    put(&mut state, P0, "Island", Zone::Library);
    cast_brainstorm(&mut state);
    let ctx = driver_context(&state);

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    event::propose_draw_attempt(&mut fit, ctx.controller);
    let events = fit.engine.event_log.clone();
    for (name, collect) in collectors {
        assert!(collect(&mut fit, &events).unwrap().is_empty(), "{name}");
    }
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    arm(&mut state, STEP_BOUND_V1);
    event::propose_draw_attempt(&mut state, ctx.controller);
    assert_eq!(state.engine.event_log, events);
    let before = state.clone();
    for (name, collect) in collectors {
        assert!(collect(&mut state, &events).is_err(), "{name}");
    }
    assert_eq!(state, before);
    expect_halt(&mut state, ctx.source);
}

#[test]
fn entry_recorders_refuse_before_inspecting_an_already_crossed_scene() {
    use crate::linked_aura_operation_v1;
    type Record = fn(&mut GameState, &event::ProposedEvent, ObjectId, usize) -> Result<(), String>;
    let recorders: [(&str, Record); 3] = [
        (
            "Heraldic Banner",
            linked_aura_operation_v1::commit_entry_color,
        ),
        (
            "Banner of Kinship",
            linked_aura_operation_v1::commit_kinship_entry,
        ),
        ("Meddling Mage", linked_aura_operation_v1::commit_mage_entry),
    ];

    let mut state = world();
    let entrant = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    let proposal = event::ProposedEvent::zone_change(entrant, Zone::Battlefield);
    let entry = state.engine.event_history.len();
    event::try_propose_and_commit(&mut state, proposal.clone()).unwrap();
    assert_eq!(state.objects.get(entrant).zone, Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Library);
    cast_brainstorm(&mut state);
    let ctx = driver_context(&state);
    let cast = state.engine.event_history.iter().position(|event|
        matches!(event, CommittedEvent::SpellCast { spell, .. } if *spell == ctx.source)).unwrap();

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    event::propose_draw_attempt(&mut fit, ctx.controller);
    for (name, record) in recorders {
        assert!(
            record(&mut fit, &proposal, entrant, entry).is_ok(),
            "{name}"
        );
    }
    assert!(effect::kaito_cunning_v75::record_cast(&mut fit, cast).is_ok());
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    arm(&mut state, STEP_BOUND_V1);
    event::propose_draw_attempt(&mut state, ctx.controller);
    let before = state.clone();
    for (name, record) in recorders {
        assert!(
            record(&mut state, &proposal, entrant, entry).is_err(),
            "{name}"
        );
    }
    assert!(effect::kaito_cunning_v75::record_cast(&mut state, cast).is_err());
    assert_eq!(state, before);
    expect_halt(&mut state, ctx.source);
}

#[test]
fn attachment_dispatch_rejects_a_crossed_interval_before_changing_links() {
    let mut origin = world();
    let equipment = put(&mut origin, P0, "Hunter's Blowgun", Zone::Battlefield);
    let host = put(&mut origin, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut origin, P0, "Island", Zone::Library);
    cast_brainstorm(&mut origin);
    let ctx = driver_context(&origin);
    let attach = |state: &mut GameState| {
        state
            .attach_object_exact(
                equipment,
                state.objects.get(equipment).zone_change_count,
                host,
                state.objects.get(host).zone_change_count,
            )
            .unwrap();
    };
    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    event::propose_draw_attempt(&mut fit, ctx.controller);
    attach(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(
        fit.objects.get(equipment).v4.attached_to.unwrap().object,
        host
    );
    assert_eq!(fit.objects.get(host).attachments.as_slice(), &[equipment]);

    let mut crossed = origin;
    arm(&mut crossed, STEP_BOUND_V1);
    event::propose_draw_attempt(&mut crossed, ctx.controller);
    let before = crossed.clone();
    attach(&mut crossed);
    assert_eq!(crossed, before);
    expect_halt(&mut crossed, ctx.source);
}

#[test]
fn a_crossing_in_the_first_players_draw_stops_the_two_player_effect() {
    let mut state = world();
    let first = put(&mut state, P0, "Forest", Zone::Library);
    let second = state.players[P1.index()].library[0];
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    cast_brainstorm(&mut state);
    let ctx = driver_context(&state);
    let op = EffectOp::EachPlayerControllingDefinitionDrawsCard {
        card_def: state.objects.get(creature).card_def,
    };
    let run = |branch: &mut GameState| effect::try_execute_v1(&op, &ctx, branch);

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 2);
    run(&mut fit).unwrap();
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.objects.get(first).zone, Zone::Hand);
    assert_eq!(fit.objects.get(second).zone, Zone::Hand);

    arm(&mut state, STEP_BOUND_V1);
    assert!(run(&mut state).is_err());
    assert_eq!(state.objects.get(first).zone, Zone::Hand);
    assert_eq!(state.objects.get(second).zone, Zone::Library);
    expect_halt(&mut state, ctx.source);
}

#[cfg(feature = "limited-fdn-fixtures")]
#[test]
fn crossing_draw_skips_the_following_countered_creature_grants() {
    let mut state = world();
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(creature).counters.plus1_plus1 = 1;
    let card = put(&mut state, P0, "Forest", Zone::Library);
    cast_brainstorm(&mut state);
    let ctx = driver_context(&state);
    let op = EffectOp::DrawForCounteredCreaturesThenGrantKeywordUntilEndOfTurn {
        keyword: Keywords::HEXPROOF,
    };
    let (fit, crossed) = at_live_receipt(
        &state,
        ctx.source,
        |branch| {
            let _ = effect::try_execute_v1(&op, &ctx, branch);
        },
        |event| matches!(event, CommittedEvent::Draw { object: Some(object), .. } if *object == card),
    );
    assert!(has_effective_keyword(&fit, creature, Keywords::HEXPROOF));
    assert!(!has_effective_keyword(
        &crossed,
        creature,
        Keywords::HEXPROOF
    ));
}

#[cfg(feature = "limited-fdn-fixtures")]
#[test]
fn a_crossed_look_move_does_not_publicize_the_card_or_continue_the_loop() {
    let mut state = world();
    let first = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    let second = put(&mut state, P0, "Elvish Mystic", Zone::Library);
    cast_brainstorm(&mut state);
    let ctx = driver_context(&state);
    let op = EffectOp::LookTopTakeCreaturesManaValueAtMostThenShuffle {
        count: 2,
        max_taken: 2,
        max_mana_value: 1,
    };
    let (fit, crossed) = at_live_receipt(
        &state,
        ctx.source,
        |branch| {
            let _ = effect::try_execute_v1(&op, &ctx, branch);
        },
        |entry| {
            matches!(entry, CommittedEvent::ZoneChange {
            object, from: Zone::Library, to: Zone::Hand, ..
        } if *object == first)
        },
    );
    assert_eq!(fit.objects.get(second).zone, Zone::Hand);
    assert_eq!(crossed.objects.get(second).zone, Zone::Library);
    let revealed_first = |scene: &GameState| {
        scene
            .known_hand_cards(P1, P0)
            .iter()
            .any(|entry| entry.object == first)
    };
    assert!(revealed_first(&fit));
    assert!(!revealed_first(&crossed));
}

#[cfg(feature = "limited-fdn-fixtures")]
#[test]
fn a_crossed_creation_does_not_dispatch_token_haste_or_create_another_token() {
    let mut state = world();
    cast_brainstorm(&mut state);
    let ctx = driver_context(&state);
    let token_def = card_def::card_id_by_name("Goblin Token").unwrap();
    let op = EffectOp::CreateTokensWithHasteUntilEndOfTurnV1 {
        token_def,
        count: 2,
    };
    let (fit, crossed) = at_live_receipt(
        &state,
        ctx.source,
        |branch| {
            let _ = effect::try_execute_v1(&op, &ctx, branch);
        },
        |entry| {
            matches!(entry, CommittedEvent::CreateToken { token_def: written, .. }
            if *written == token_def)
        },
    );
    let tokens = |scene: &GameState| {
        scene.players[P0.index()]
            .battlefield
            .iter()
            .copied()
            .filter(|&object| scene.objects.get(object).card_def == token_def)
            .collect::<Vec<_>>()
    };
    assert_eq!(tokens(&fit).len(), 2);
    assert!(tokens(&fit).iter().all(|&object| has_effective_keyword(
        &fit,
        object,
        Keywords::HASTE
    )));
    let created = tokens(&crossed);
    assert_eq!(created.len(), 1);
    assert!(!has_effective_keyword(
        &crossed,
        created[0],
        Keywords::HASTE
    ));
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn partial_collection_returns_the_removed_row_loan_and_names_its_source() {
    use crate::effect::sphinxs_tutelage_v1_tests as fixture;

    let mut state = fixture::ready(P0, &["Forest"; 4]);
    let tutelage = fixture::paid_tutelage(&mut state, P0);
    cast_brainstorm(&mut state);
    let ctx = driver_context(&state);
    let (fit, crossed) = at_live_receipt(
        &state,
        ctx.source,
        |branch| {
            if !event::draw_instruction(branch, ctx.controller, 2) {
                return;
            }
            // The owning collector receives the actual row held by the
            // resolver. The fixture stages that handoff from the paid stack.
            let held = branch.stack.pop().unwrap();
            let before = branch.stack.clone();
            assert_eq!(held.source, ctx.source);
            let captures = crate::trigger::capture_triggers_without_sba_owning(branch, &held);
            assert_eq!(branch.stack, before);
            if crossed_v1(branch).is_ok() {
                assert_eq!(captures.len(), 2);
                assert!(captures.iter().all(|trigger| trigger.source == tutelage));
            } else {
                // A crossed collection settles at the held row's source
                // before it returns, and hands no trigger back.
                assert_eq!(
                    branch.engine.halted,
                    Some((UnsupportedMechanic::StepBoundExceeded, ctx.source))
                );
                assert!(captures.is_empty());
            }
        },
        |event| matches!(event, CommittedEvent::SphinxsTutelageCollectedV1 { .. }),
    );
    assert!(fit.stack.is_empty());
    assert!(crossed.stack.is_empty());
}

#[cfg(feature = "limited-fdn-fixtures")]
fn select_targets_until_priority(state: &mut GameState, source: ObjectId, target: Target) {
    for _ in 0..8 {
        let decision = advance_until_decision(state);
        match decision {
            Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } if spell == source && legal_targets.contains(&target) => {
                step(state, Action::ChooseTarget(target)).unwrap();
            }
            Decision::ChooseTargets {
                spell,
                can_finish: true,
                ..
            } if spell == source => {
                step(state, Action::FinishEffectSelection).unwrap();
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.last().is_some_and(|item| item.source == source) =>
            {
                return;
            }
            other => panic!("unexpected targeting decision for {source:?}: {other:?}"),
        }
    }
    panic!("the targeting operation must reach priority");
}

#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn collected_evidence_stops_after_the_first_crossing_exile() {
    let mut state = world();
    let a = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    let b = put(&mut state, P0, "Elvish Mystic", Zone::Graveyard);
    let target = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let spell = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    act(&mut state, Action::CastSpell(spell));
    select_targets_until_priority(&mut state, spell, Target::Object(target));
    let ctx = driver_context(&state);
    let plan = crate::standard_keywords_v1::evidence_plan(&state, P0, 2).unwrap();
    assert_eq!(plan.len(), 2);
    let op = EffectOp::CounterUnlessCollectsEvidence {
        ward_target: ctx.target_contracts[0],
        targeting_stack_item: ctx.stack_item_id.unwrap(),
        minimum_mana_value: 2,
    };
    let (fit, crossed) = at_live_receipt(
        &state,
        ctx.source,
        |branch| {
            let _ = effect::try_execute_v1(&op, &ctx, branch);
        },
        |entry| {
            matches!(entry, CommittedEvent::ZoneChange {
            object, from: Zone::Graveyard, to: Zone::Exile, ..
        } if *object == plan[0])
        },
    );
    assert_eq!(fit.objects.get(a).zone, Zone::Exile);
    assert_eq!(fit.objects.get(b).zone, Zone::Exile);
    assert_eq!(crossed.objects.get(plan[0]).zone, Zone::Exile);
    assert_eq!(crossed.objects.get(plan[1]).zone, Zone::Graveyard);
}

#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn monstrous_rage_does_not_attach_the_role_after_its_creation_crosses() {
    let mut state = world();
    let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let spell = put(&mut state, P0, "Monstrous Rage", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    act(&mut state, Action::CastSpell(spell));
    select_targets_until_priority(&mut state, spell, Target::Object(host));
    let role_def = card_def::card_id_by_name("Monster Role Token").unwrap();
    let (fit, crossed) = at_live_receipt(
        &state,
        spell,
        |branch| {
            let _ = resolve_top_of_stack(branch);
        },
        |entry| {
            matches!(entry, CommittedEvent::CreateToken { token_def, .. }
            if *token_def == role_def)
        },
    );
    assert_eq!(fit.objects.get(host).attachments.len(), 1);
    assert!(crossed.objects.get(host).attachments.is_empty());
}

#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn tersa_stops_before_the_next_discard_or_draw_frame() {
    let mut state = world();
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P0, "Forest", Zone::Hand);
    let drawn = [
        put(&mut state, P0, "Forest", Zone::Library),
        put(&mut state, P0, "Island", Zone::Library),
    ];
    let source = put(&mut state, P0, "Tersa Lightshatter", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    cast_untargeted_spell(&mut state, source);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let trigger = state.stack.last().unwrap();
    assert_eq!(trigger.source, source);
    assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    for object in [first, second] {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets { source: choice_source, legal_targets, .. }
                if choice_source == source && legal_targets.contains(&Target::Object(object))
        ));
        step(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(object)),
        )
        .unwrap();
    }
    assert!(state
        .engine
        .pending_effect
        .as_ref()
        .unwrap()
        .choice
        .is_none());
    let (fit, crossed) = at_live_receipt(
        &state,
        source,
        |branch| {
            let _ = resume_owned_pending_effect(branch);
        },
        |entry| {
            matches!(entry, CommittedEvent::ZoneChange {
            object, from: Zone::Hand, to: Zone::Graveyard, ..
        } if *object == first)
        },
    );
    assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(second).zone, Zone::Hand);
    for object in drawn {
        assert_eq!(fit.objects.get(object).zone, Zone::Hand);
        assert_eq!(crossed.objects.get(object).zone, Zone::Library);
    }
}

#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn thousand_moons_smithy_stops_at_the_first_crossing_tap() {
    let mut state = world();
    state.step = Step::Draw;
    let source = put(&mut state, P0, "Thousand Moons Smithy", Zone::Battlefield);
    let creatures = std::array::from_fn::<_, 5, _>(|_| {
        put(&mut state, P0, "Llanowar Elves", Zone::Battlefield)
    });
    put(&mut state, P0, "Forest", Zone::Library);
    for _ in 0..12 {
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        if state.stack.last().is_some_and(|row| row.source == source) {
            break;
        }
        step(&mut state, Action::Pass).unwrap();
    }
    assert_eq!(state.stack.last().unwrap().source, source);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    for object in creatures {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(object))
        ));
        step(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(object)),
        )
        .unwrap();
    }
    assert!(state
        .engine
        .pending_effect
        .as_ref()
        .unwrap()
        .choice
        .is_none());
    let (fit, crossed) = at_live_receipt(
        &state,
        source,
        |branch| {
            let _ = resume_owned_pending_effect(branch);
        },
        |entry| matches!(entry, CommittedEvent::Tap { object } if *object == creatures[0]),
    );
    assert_eq!(fit.objects.get(source).v4.face_index, 1);
    assert!(creatures
        .iter()
        .all(|&object| fit.objects.get(object).tapped));
    assert_eq!(crossed.objects.get(source).v4.face_index, 0);
    assert!(crossed.objects.get(creatures[0]).tapped);
    assert!(creatures[1..]
        .iter()
        .all(|&object| !crossed.objects.get(object).tapped));
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn spinner_owned_resume_returns_the_public_stack_loan() {
    let mut state = world();
    let spinner = put(&mut state, P0, "Spinner of Souls", Zone::Battlefield);
    let victim = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    put(&mut state, P0, "Forest", Zone::Library);
    let found = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    let below = cast_brainstorm(&mut state);
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    act(&mut state, Action::CastSpell(bolt));
    select_targets_until_priority(&mut state, bolt, Target::Object(victim));
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let trigger = state.stack.last().unwrap();
    assert_eq!(trigger.source, spinner);
    assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectOption { source, option_count: 2, .. } if source == spinner
    ));
    step(&mut state, Action::ChooseEffectOption(1)).unwrap();

    let resolving = state.stack.last().unwrap();
    assert!(
        crate::spinner_of_souls_v1::acquire_resume_owner(&state, resolving)
            .unwrap()
            .is_some()
    );
    let remaining = state.stack[..state.stack.len() - 1].to_vec();
    assert_eq!(remaining.last().unwrap().source, below);

    let run = |branch: &mut GameState| resume_owned_pending_effect(branch);
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    assert!(run(&mut pilot).is_none());
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=64).contains(&cost));
    assert_eq!(pilot.engine.halted, None);
    assert_eq!(pilot.objects.get(found).zone, Zone::Hand);
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert!(run(&mut fit).is_none());
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, pilot);

    // The first resumed effect frame crosses before any reveal or move.
    let mut crossed = state;
    arm(&mut crossed, STEP_BOUND_V1);
    let history = crossed.engine.event_history.clone();
    let journal = crossed.observation_journal.clone();
    assert_eq!(
        run(&mut crossed),
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: spinner,
        })
    );
    assert_eq!(crossed.stack, remaining);
    assert_eq!(crossed.engine.event_history, history);
    assert_eq!(crossed.observation_journal.notes(), journal.notes());
    assert_eq!(crossed.objects.get(found).zone, Zone::Library);
    expect_halt(&mut crossed, spinner);
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
mod limited {
    use super::*;

    fn publish(state: &mut GameState, name: &str, mana: &[(ManaColor, u8)]) -> ObjectId {
        let card = put(state, P0, name, Zone::Hand);
        for &(color, count) in mana {
            state.players[P0.index()].mana_pool[color.pool_index()] = count;
        }
        act(state, Action::CastSpell(card));
        card
    }

    #[test]
    fn linked_return_retains_the_exile_link_at_a_crossed_entry() {
        let mut state = world();
        let target = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let source = put(&mut state, P0, "Banishing Light", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        cast_untargeted_spell(&mut state, source);
        for _ in 0..2 {
            act(&mut state, Action::Pass);
        }
        select_targets_until_priority(&mut state, source, Target::Object(target));
        for _ in 0..2 {
            act(&mut state, Action::Pass);
        }
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert!(state.stack.is_empty());
        assert_eq!(state.objects.get(target).zone, Zone::Exile);
        assert_eq!(state.engine.linked_exile_records.len(), 1);
        let retained = state.engine.linked_exile_records.clone();
        let departure = [(source, state.objects.get(source).zone_change_count)];

        let removal = put(&mut state, P0, "Broken Wings", Zone::Hand);
        state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 1;
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        act(&mut state, Action::CastSpell(removal));
        select_targets_until_priority(&mut state, removal, Target::Object(source));
        let ctx = driver_context(&state);
        let (fit, _) = at_live_receipt(
            &state,
            ctx.source,
            |branch| {
                let _ = resolve_top_of_stack(branch);
                if crossed_v1(branch).is_err() {
                    assert_eq!(branch.objects.get(target).zone, Zone::Exile);
                    assert_eq!(branch.engine.linked_exile_records, retained);
                    let before = branch.clone();
                    assert!(
                        crate::linked_aura_operation_v1::return_departures(branch, &departure)
                            .is_err()
                    );
                    assert_eq!(*branch, before);
                }
            },
            |event| {
                matches!(event, CommittedEvent::ZoneChange {
                    object, from: Zone::Battlefield, to: Zone::Graveyard, ..
                } if *object == source)
            },
        );
        assert_eq!(fit.objects.get(target).zone, Zone::Battlefield);
        assert!(fit.engine.linked_exile_records.is_empty());
    }

    #[test]
    fn lathril_binder_stops_before_validating_a_crossing_receipt() {
        let mut state = world();
        let source = put(
            &mut state,
            P0,
            "Lathril, Blade of the Elves",
            Zone::Battlefield,
        );
        let mut blocked = false;
        for _ in 0..24 {
            let decision = advance_until_decision(&mut state);
            let action = match decision {
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![source]),
                Decision::DeclareBlockers { .. } => {
                    blocked = true;
                    Action::DeclareBlockers(Vec::new())
                }
                Decision::CastSpellOrPass { player: P1, .. }
                    if blocked && state.step == Step::DeclareBlockers =>
                {
                    break
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                other => panic!("unexpected Lathril combat decision: {other:?}"),
            };
            step(&mut state, action).unwrap();
        }
        assert!(blocked);
        assert_eq!(state.step, Step::DeclareBlockers);
        assert_eq!(state.priority_player, P1);

        let (fit, crossed) = at_live_receipt(
            &state,
            source,
            |branch| {
                step(branch, Action::Pass).unwrap();
                let _ = advance_until_decision_in_driver_v1(branch);
            },
            |entry| matches!(entry, CommittedEvent::LathrilCombatObservedV1 { .. }),
        );
        assert!(fit.stack.iter().any(|row| row.source == source));
        assert!(crossed.stack.is_empty());
    }

    #[test]
    fn tutelage_stops_at_both_mill_receipts_before_queuing_frames() {
        use crate::effect::sphinxs_tutelage_v1_tests as fixture;

        let mut state = fixture::ready(P0, &["Elvish Mystic", "Llanowar Elves"]);
        let source = fixture::paid_tutelage(&mut state, P0);
        fixture::activate_to_discard(&mut state, P0, source);
        let discard = advance_until_decision(&mut state);
        fixture::respond(&mut state, discard, false);
        select_targets_until_priority(&mut state, source, Target::Player(P1));
        at_live_receipt(
            &state,
            source,
            |branch| {
                let _ = resolve_top_of_stack(branch);
            },
            |entry| matches!(entry, CommittedEvent::SphinxsTutelageMillStartedV1 { .. }),
        );
        // Begin the second sweep from normal priority. The first pick
        // determines both positions of the pair.
        let mut ordered = state;
        fixture::to_mill_order(&mut ordered);
        let pick = advance_until_decision(&mut ordered);
        assert!(matches!(pick, Decision::ChooseEffectTargets { .. }));
        fixture::respond(&mut ordered, pick, false);
        let pending = ordered.engine.pending_effect.as_ref().unwrap();
        assert!(pending.choice.is_none() && pending.answered_choice_guard.is_some());
        let (fit, _) = at_live_receipt(
            &ordered,
            source,
            |branch| {
                let _ = resume_owned_pending_effect(branch);
            },
            |entry| matches!(entry, CommittedEvent::SphinxsTutelageMillBatchV1 { .. }),
        );
        assert!(fit.players[P1.index()].library.is_empty());
        assert!(fit.engine.pending_effect.is_none());
    }

    #[test]
    fn exsanguinate_does_not_measure_life_lost_after_crossing() {
        let mut state = world();
        let source = publish(
            &mut state,
            "Exsanguinate",
            &[(ManaColor::B, 2), (ManaColor::C, 3)],
        );
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectOption { source: offered, .. } if offered == source
        ));
        step(&mut state, Action::ChooseEffectOption(3)).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.stack.last().unwrap().source, source);

        let (fit, crossed) = at_live_receipt(
            &state,
            source,
            |branch| {
                let _ = resolve_top_of_stack(branch);
            },
            |entry| {
                matches!(
                    entry,
                    CommittedEvent::LifeLoss {
                        player: P1,
                        amount: 3
                    }
                )
            },
        );
        assert_eq!(fit.players[P0.index()].life, 23);
        assert_eq!(crossed.players[P0.index()].life, 20);
        assert_eq!(crossed.players[P1.index()].life, 17);
    }

    #[test]
    fn bind_the_monster_does_not_read_host_power_after_the_tap_crosses() {
        let mut state = world();
        let host = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let source = publish(&mut state, "Bind the Monster", &[(ManaColor::U, 1)]);
        select_targets_until_priority(&mut state, source, Target::Object(host));
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Complete
        );
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        let row = state.stack.last().unwrap();
        assert_eq!(row.source, source);
        assert_eq!(row.kind, StackItemKind::TriggeredAbility);

        let (fit, crossed) = at_live_receipt(
            &state,
            source,
            |branch| {
                let _ = resolve_top_of_stack(branch);
            },
            |entry| matches!(entry, CommittedEvent::Tap { object } if *object == host),
        );
        assert!(crossed.objects.get(host).tapped);
        assert_eq!(fit.players[P0.index()].life, 19);
        assert_eq!(crossed.players[P0.index()].life, 20);
    }

    #[test]
    fn paid_amulet_stops_at_the_first_effect_or_completion_crossing() {
        use crate::event::ravenous_amulet_paid_future_tests::{cast_amulet, finish, paid_priority};
        use crate::policy_observation_v6::tests::advance_to_next_main_for;

        let (mut state, source) = cast_amulet(P0);
        let victim = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let spare = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 1;
        act(&mut state, Action::ActivateAbility(source, 0));
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseCostTargets { ref candidates, remaining: 1, .. }
                if candidates.contains(&victim) && candidates.contains(&spare)
        ));
        step(&mut state, Action::ChooseCostTarget(victim)).unwrap();
        assert_eq!(state.objects.get(spare).zone, Zone::Battlefield);
        paid_priority(&mut state, P0);
        assert_eq!(state.objects.get(victim).zone, Zone::Graveyard);
        assert!(state.objects.get(source).tapped);
        assert_eq!(
            state.players[P0.index()].mana_pool[ManaColor::C.pool_index()],
            0
        );
        let hand = state.players[P0.index()].hand.len();

        let resolve = |branch: &mut GameState| {
            late_charges_v1::take_crossings();
            assert_eq!(branch.stack.last().unwrap().source, source);
            // The resolution scope can restore the halt after a spurious refusal.
            // Check progress as well as the halt before the next driver pass.
            assert_eq!(resolve_top_of_stack(branch), ResolutionProgress::Complete);
            if crossed_v1(branch).is_err() {
                assert_eq!(late_charges_v1::take_crossings(), 1);
                assert_eq!(
                    branch.engine.halted,
                    Some((UnsupportedMechanic::StepBoundExceeded, source))
                );
            }
        };
        let (_, removed) = at_live_receipt(&state, source, resolve, |event| {
            matches!(event, CommittedEvent::RavenousRemovedV1 { .. })
        });
        assert!(removed.stack.is_empty());
        assert_eq!(removed.players[P0.index()].hand.len(), hand);
        assert_eq!(removed.objects.get(source).counters.soul, 0);

        let (fit, draw) = at_live_receipt(&state, source, resolve, |event| {
            matches!(
                event,
                CommittedEvent::Draw {
                    player: P0,
                    object: Some(_)
                }
            )
        });
        assert_eq!(fit.players[P0.index()].hand.len(), hand + 1);
        assert_eq!(fit.objects.get(source).counters.soul, 1);
        assert_eq!(draw.players[P0.index()].hand.len(), hand + 1);
        assert_eq!(draw.objects.get(source).counters.soul, 0);
        assert!(draw.stack.is_empty());

        // The completion itself stays committed. expect_halt also checks the
        // late-work probe immediately before completion validation.
        let (_, completed) = at_live_receipt(&state, source, resolve, |event| {
            matches!(event, CommittedEvent::RavenousCompletedV1 { .. })
        });
        assert_eq!(completed.objects.get(source).counters.soul, 1);

        finish(&mut state);
        advance_to_next_main_for(&mut state, P0);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 4;
        act(&mut state, Action::ActivateAbility(source, 1));
        paid_priority(&mut state, P0);
        assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
        let life = state.players[P1.index()].life;
        let (fit, loss) = at_live_receipt(&state, source, resolve, |event| {
            matches!(
                event,
                CommittedEvent::LifeLoss {
                    player: P1,
                    amount: 1
                }
            )
        });
        assert_eq!(fit.players[P1.index()].life, life - 1);
        assert_eq!(loss.players[P1.index()].life, life - 1);
        assert!(loss.stack.is_empty());
    }

    #[test]
    fn ravenous_amulet_soul_input_crossing_does_not_place_the_counter() {
        let (mut state, source) = crate::event::ravenous_amulet_paid_future_tests::cast_amulet(P0);
        let victim = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 1;
        act(&mut state, Action::ActivateAbility(source, 0));
        loop {
            match advance_until_decision(&mut state) {
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert!(candidates.contains(&victim));
                    step(&mut state, Action::ChooseCostTarget(victim)).unwrap();
                }
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("unexpected Ravenous Amulet decision: {other:?}"),
            }
        }
        assert_eq!(state.stack.last().unwrap().source, source);
        assert_eq!(state.objects.get(victim).zone, Zone::Graveyard);
        let (fit, crossed) = at_live_receipt(
            &state,
            source,
            |branch| {
                let _ = resolve_top_of_stack(branch);
            },
            |entry| matches!(entry, CommittedEvent::SoulCounterInputV1 { .. }),
        );
        assert_eq!(fit.objects.get(source).counters.soul, 1);
        assert_eq!(crossed.objects.get(source).counters.soul, 0);
    }

    #[test]
    fn fiery_annihilation_does_not_install_a_replacement_after_its_receipt_crosses() {
        let mut state = world();
        let victim = put(&mut state, P1, "Rune-Sealed Wall", Zone::Battlefield);
        let source = publish(
            &mut state,
            "Fiery Annihilation",
            &[(ManaColor::R, 1), (ManaColor::C, 2)],
        );
        select_targets_until_priority(&mut state, source, Target::Object(victim));
        let (fit, crossed) = at_live_receipt(
            &state,
            source,
            |branch| {
                let _ = resolve_top_of_stack(branch);
            },
            |entry| {
                matches!(
                    entry,
                    CommittedEvent::ExileIfDiesReplacementInstalledV1 { .. }
                )
            },
        );
        assert!(fit
            .engine
            .active_replacements
            .iter()
            .any(|repl| repl.source == source));
        assert!(!crossed
            .engine
            .active_replacements
            .iter()
            .any(|repl| repl.source == source));
        assert_eq!(crossed.objects.get(victim).damage, 5);
    }

    #[test]
    fn edict_stops_at_the_first_staged_sacrifice_receipt() {
        let mut state = world();
        let first = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let second = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let edict = publish(
            &mut state,
            "Blasphemous Edict",
            &[(ManaColor::B, 2), (ManaColor::C, 3)],
        );
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        let start = state.engine.event_history.len();
        let mut pilot = state.clone();
        start_at(&mut pilot, 0);
        assert_eq!(
            resolve_top_of_stack(&mut pilot),
            ResolutionProgress::Complete
        );
        let cost = steps_since_decision_v1(&pilot);
        assert!((1..=64).contains(&cost));
        let receipts: Vec<_> = pilot
            .engine
            .event_history
            .range_v2(start..)
            .iter()
            .enumerate()
            .filter_map(|(at, event)| {
                matches!(event, CommittedEvent::BlasphemousEdictReceiptV1 { journal }
                    if matches!(journal.as_ref(), crate::edict_receipts_v1::JournalV1::Sacrifice { .. }))
                    .then_some(at)
            })
            .collect();
        assert_eq!(receipts.len(), 2, "one sacrifice receipt per victim");
        assert_eq!(pilot.objects.get(first).zone, Zone::Graveyard);
        assert_eq!(pilot.objects.get(second).zone, Zone::Graveyard);

        let mut fit = state.clone();
        start_at(&mut fit, STEP_BOUND_V1 - cost);
        assert_eq!(resolve_top_of_stack(&mut fit), ResolutionProgress::Complete);
        assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
        assert_eq!(fit, pilot);

        // A single resumable frame precedes the transaction. Even reads
        // of the second victim or of the destinations on the discarded
        // world must stop when the preceding receipt crosses.
        for receipt in receipts {
            let mut crossed = state.clone();
            let receipt_step = 2 + receipt as u64;
            arm(&mut crossed, STEP_BOUND_V1 + 1 - receipt_step);
            crate::step_bound_v1::late_reads_v1::take();
            let _ = resolve_top_of_stack(&mut crossed);
            let reads = crate::step_bound_v1::late_reads_v1::take();
            assert!(reads.is_empty(), "receipt {receipt}: {reads:?}");
            assert_eq!(crossed.engine.event_history, state.engine.event_history);
            assert_eq!(
                crossed.observation_journal.notes(),
                state.observation_journal.notes()
            );
            assert_eq!(crossed.objects.get(first).zone, Zone::Battlefield);
            assert_eq!(crossed.objects.get(second).zone, Zone::Battlefield);
            expect_halt(&mut crossed, edict);
        }
    }

    #[test]
    fn liliana_stops_at_the_cut_receipt_before_the_next_sacrifice_operation() {
        use crate::effect::liliana_dreadhorde_v1::JournalV1;

        let mut state = world();
        let first = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
        let second = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
        let liliana = publish(
            &mut state,
            "Liliana, Dreadhorde General",
            &[(ManaColor::B, 2), (ManaColor::C, 4)],
        );
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert!(state.engine.pending_cast.is_none());
        assert_eq!(state.stack.last().unwrap().source, liliana);
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Complete
        );
        act(&mut state, Action::ActivateAbility(liliana, 1));
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        for point in 0..4 {
            let (fit, crossed) = at_live_receipt(
                &state,
                liliana,
                |branch| {
                    let _ = resolve_top_of_stack(branch);
                },
                |event| match point {
                    0 => matches!(event, CommittedEvent::LilianaDreadhordeV1 { journal }
                        if matches!(journal.as_ref(), JournalV1::Started { .. })),
                    1 => matches!(event, CommittedEvent::LilianaDreadhordeV1 { journal }
                        if matches!(journal.as_ref(), JournalV1::CommitInput { .. })),
                    2 => {
                        matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == first)
                    }
                    _ => matches!(event, CommittedEvent::ZoneChange {
                        object, from: Zone::Battlefield, to: Zone::Graveyard, ..
                    } if *object == first),
                },
            );
            assert_eq!(fit.objects.get(first).zone, Zone::Graveyard);
            assert_eq!(fit.objects.get(second).zone, Zone::Graveyard);
            if point < 3 {
                assert_eq!(crossed.objects.get(first).zone, Zone::Battlefield);
            }
            assert_eq!(crossed.objects.get(second).zone, Zone::Battlefield);
        }
    }

    #[test]
    fn chandra_grant_crossing_has_no_completion_receipt() {
        use crate::effect::chandra_flameshaper_v1::JournalV74;

        let mut state = world();
        let chosen = put(&mut state, P0, "Forest", Zone::Library);
        put(&mut state, P0, "Island", Zone::Library);
        put(&mut state, P0, "Swamp", Zone::Library);
        let source = publish(
            &mut state,
            "Chandra, Flameshaper",
            &[(ManaColor::R, 2), (ManaColor::C, 5)],
        );
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert!(state.engine.pending_cast.is_none());
        assert_eq!(state.stack.last().unwrap().source, source);
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Complete
        );
        act(&mut state, Action::ActivateAbility(source, 0));
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.stack.last().unwrap().source, source);
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Suspended
        );
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets { source: offered, legal_targets, .. }
                if offered == source && legal_targets.contains(&Target::Object(chosen))
        ));
        step(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(chosen)),
        )
        .unwrap();
        let (fit, crossed) = at_live_receipt(
            &state,
            source,
            |branch| {
                let _ = resume_owned_pending_effect(branch);
            },
            |entry| {
                matches!(entry, CommittedEvent::ChandraFlameshaperV74 { journal }
                if matches!(journal.as_ref(), JournalV74::Granted { .. }))
            },
        );
        let completed = |scene: &GameState| {
            scene.engine.event_history.iter().any(|entry| {
                matches!(entry, CommittedEvent::ChandraFlameshaperV74 { journal }
                if matches!(journal.as_ref(), JournalV74::Completed { .. }))
            })
        };
        assert!(completed(&fit));
        assert!(!completed(&crossed));
        assert!(crossed
            .engine
            .exile_play_permissions
            .iter()
            .any(|grant| grant.object == chosen
                && grant.holder == P0
                && grant.zone_change_generation == crossed.objects.get(chosen).zone_change_count));
    }

    #[test]
    fn niv_damage_dispatch_stops_between_two_observers() {
        let mut state = world();
        let bolt = publish(&mut state, "Lightning Bolt", &[(ManaColor::R, 1)]);
        select_targets_until_priority(&mut state, bolt, Target::Player(P1));
        let ctx = driver_context(&state);
        // This is the event-time battlefield before the next SBA checkpoint.
        let first = put(&mut state, P0, "Niv-Mizzet, Visionary", Zone::Battlefield);
        let second = put(&mut state, P0, "Niv-Mizzet, Visionary", Zone::Battlefield);
        let (fit, crossed) = at_live_receipt(
            &state,
            ctx.source,
            |branch| {
                let _ = event::try_propose_and_commit(
                    branch,
                    event::damage_from_exec_ctx_v1(&ctx, Target::Player(P1), 3),
                );
            },
            |event| {
                matches!(
                    event,
                    CommittedEvent::NivMizzetVisionaryDamageV1 { observer, .. } if observer.source == first
                )
            },
        );
        let second_saw_damage = |state: &GameState| {
            state.engine.event_history.iter().any(|event| matches!(
                event,
                CommittedEvent::NivMizzetVisionaryDamageV1 { observer, .. } if observer.source == second
            ))
        };
        assert!(second_saw_damage(&fit));
        assert!(!second_saw_damage(&crossed));
    }
}

#[cfg(feature = "eternal-fixtures")]
mod eternal {
    use super::*;
    use crate::step_bound_v1::receipt_tests_v1::{scoped_watch_move, MOVE_CHARGE};

    #[test]
    fn bloom_kin_discards_its_staged_search_at_the_first_move() {
        let mut state = world();
        let source = put(&mut state, P0, "Flourishing Bloom-Kin", Zone::Battlefield);
        state.objects.get_mut(source).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
            disguised: true,
            lookers: 1,
            hidden_by: None,
            hidden_by_source: None,
        });
        for name in ["Forest", "Island", "Island", "Island", "Island"] {
            put(&mut state, P0, name, Zone::Battlefield);
        }
        let first = put(&mut state, P0, "Forest", Zone::Library);
        let second = put(&mut state, P0, "Forest", Zone::Library);
        act(&mut state, Action::ActivateAbility(source, 255));
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.stack.last().unwrap().source, source);
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Suspended
        );
        for card in [first, second] {
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(card))
            ));
            step(&mut state, Action::ChooseEffectTarget(Target::Object(card))).unwrap();
        }
        assert!(state
            .engine
            .pending_effect
            .as_ref()
            .unwrap()
            .choice
            .is_none());

        let mut pilot = state.clone();
        start_at(&mut pilot, 0);
        let watch = scoped_watch_move(first, Zone::Library, Zone::Battlefield);
        assert!(resume_owned_pending_effect(&mut pilot).is_none());
        let (move_step, false) = MOVE_CHARGE.take().unwrap() else {
            panic!("the pilot's first Forest must fit");
        };
        drop(watch);
        assert_eq!(pilot.engine.halted, None);
        assert_eq!(pilot.objects.get(first).zone, Zone::Battlefield);
        assert!(pilot.objects.get(first).tapped);
        assert_eq!(pilot.objects.get(second).zone, Zone::Hand);
        let cost = steps_since_decision_v1(&pilot);

        let mut fit = state.clone();
        start_at(&mut fit, STEP_BOUND_V1 - cost);
        assert!(resume_owned_pending_effect(&mut fit).is_none());
        assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
        assert_eq!(fit, pilot);

        let history = state.engine.event_history.clone();
        let journal = state.observation_journal.clone();
        arm(&mut state, STEP_BOUND_V1 + 1 - move_step);
        let _watch = scoped_watch_move(first, Zone::Library, Zone::Battlefield);
        assert_eq!(
            resume_owned_pending_effect(&mut state),
            Some(Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source,
            })
        );
        assert_eq!(MOVE_CHARGE.take(), Some((STEP_BOUND_V1 + 1, true)));
        assert_eq!(state.engine.event_history, history);
        assert_eq!(state.observation_journal.notes(), journal.notes());
        assert_eq!(state.players[P0.index()].library, [first, second]);
        expect_halt(&mut state, source);
    }

    fn answered_hideaway(exhaust_shuffle: bool) -> (GameState, ObjectId, [ObjectId; 4]) {
        let mut state =
            GameState::new_from_libraries_environment_v2(&[], &[], crate::rl::card_name, 17);
        state.step = Step::Main1;
        put(&mut state, P1, "Island", Zone::Library);
        let cards = ["Island", "Forest", "Plains", "Swamp"]
            .map(|name| put(&mut state, P0, name, Zone::Library));
        let isle = put(&mut state, P0, "Shelldock Isle", Zone::Hand);
        if exhaust_shuffle {
            let mut saved = serde_json::to_value(&state).unwrap();
            saved["environment_randomization_v2"]["next_live_shuffle_ordinal"][0] =
                serde_json::Value::from(u64::MAX);
            state = serde_json::from_value(saved).unwrap();
        }
        act(&mut state, Action::PlayLand(isle));
        for _ in 0..8 {
            let decision = advance_until_decision(&mut state);
            match decision {
                Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                    step(&mut state, Action::Pass).unwrap();
                }
                Decision::ChooseEffectTargets {
                    source,
                    legal_targets,
                    ..
                } if source == isle => {
                    assert!(legal_targets.contains(&Target::Object(cards[0])));
                    step(
                        &mut state,
                        Action::ChooseEffectTarget(Target::Object(cards[0])),
                    )
                    .unwrap();
                    assert!(state
                        .engine
                        .pending_effect
                        .as_ref()
                        .unwrap()
                        .choice
                        .is_none());
                    return (state, isle, cards);
                }
                other => panic!("unexpected Shelldock Isle decision: {other:?}"),
            }
        }
        panic!("Shelldock Isle did not issue hideaway");
    }

    #[test]
    fn shelldock_isle_carries_a_refused_hideaway_transactions_steps() {
        let (ready, isle, cards) = answered_hideaway(false);
        let mut pilot = ready.clone();
        start_at(&mut pilot, 0);
        let watch = scoped_watch_move(cards[0], Zone::Library, Zone::Exile);
        assert!(resume_owned_pending_effect(&mut pilot).is_none());
        let (exile_step, false) = MOVE_CHARGE.take().unwrap() else {
            panic!("the pilot's hideaway must fit");
        };
        drop(watch);
        let cost = steps_since_decision_v1(&pilot);
        assert!((1..=64).contains(&cost));
        assert_eq!(pilot.engine.halted, None);
        assert_eq!(pilot.objects.get(cards[0]).zone, Zone::Exile);

        let mut fit = ready.clone();
        start_at(&mut fit, STEP_BOUND_V1 - cost);
        assert!(resume_owned_pending_effect(&mut fit).is_none());
        assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
        assert_eq!(fit, pilot);

        let mut crossed = ready;
        let watch = scoped_watch_move(cards[0], Zone::Library, Zone::Exile);
        arm(&mut crossed, STEP_BOUND_V1 + 1 - exile_step);
        let history = crossed.engine.event_history.clone();
        assert_eq!(
            resume_owned_pending_effect(&mut crossed),
            Some(Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: isle,
            })
        );
        assert_eq!(MOVE_CHARGE.take(), Some((STEP_BOUND_V1 + 1, true)));
        drop(watch);
        assert_eq!(crossed.engine.event_history, history);
        assert_eq!(crossed.objects.get(cards[0]).zone, Zone::Library);
        expect_halt(&mut crossed, isle);

        // All moves fit, then the actual partial shuffle refuses because
        // the owner's next ordinal cannot advance. The discarded scene's
        // work still includes every move up to the refusal.
        let (mut refused, _, cards) = answered_hideaway(true);
        let history = refused.engine.event_history.clone();
        let journal = refused.observation_journal.clone();
        let watch = scoped_watch_move(cards[3], Zone::Library, Zone::Library);
        start_at(&mut refused, 0);
        assert!(resume_owned_pending_effect(&mut refused).is_none());
        let (last_move, false) = MOVE_CHARGE.take().unwrap() else {
            panic!("the staged bottom moves must fit");
        };
        drop(watch);
        assert_eq!(steps_since_decision_v1(&refused), last_move);
        assert_eq!(
            refused.engine.halted,
            Some((UnsupportedMechanic::InvalidEffectContinuation, isle))
        );
        assert_eq!(refused.engine.event_history, history);
        assert_eq!(refused.observation_journal.notes(), journal.notes());
        assert_eq!(refused.players[P0.index()].library, cards);
    }
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn progenitus_input_crossing_stops_before_moving_the_discard() {
    let mut state = world();
    put(&mut state, P0, "Forest", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    let card = put(&mut state, P0, "Progenitus", Zone::Hand);
    // A single cleanup discard has no resolving spell or ability.
    let (fit, crossed) = at_live_receipt(
        &state,
        ObjectId(0),
        |branch| commit_discarded_card(branch, card),
        |row| matches!(row, CommittedEvent::ProgenitusInputV1 { input } if input.source.source == card),
    );
    assert_eq!(fit.objects.get(card).zone, Zone::Library);
    assert!(fit.engine.event_history.iter().any(|row| matches!(
        row, CommittedEvent::ProgenitusShuffledV1 { source, .. } if source.source == card
    )));
    assert_eq!(crossed.objects.get(card), state.objects.get(card));
    assert_eq!(
        crossed.players[P0.index()].hand,
        state.players[P0.index()].hand
    );
    assert_eq!(
        crossed.players[P0.index()].library,
        state.players[P0.index()].library
    );
    assert_eq!(crossed.engine.event_log, state.engine.event_log);
    assert_ne!(fit.legacy_rng(), state.legacy_rng());
    assert_eq!(crossed.legacy_rng(), state.legacy_rng());
}

#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn bolt_replacement_order_stops_at_each_input_shield_and_completion() {
    use crate::effect::crystal_prevention_v1::PreventionV1;
    use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
    use crate::event::{ActiveReplacement, ReplacementEffectKind};
    for (card, controller, shield) in [("Crystal Barricade", P1, 2), ("Twinflame Tyrant", P0, 3)] {
        let mut origin = world();
        put(&mut origin, controller, card, Zone::Battlefield);
        let target = put(&mut origin, P1, "Shivan Dragon", Zone::Battlefield);
        origin.engine.next_replacement_id = 78;
        origin.engine.active_replacements.push(ActiveReplacement {
            id: 77,
            source: target,
            kind: ReplacementEffectKind::PreventNextDamage {
                target: Target::Object(target),
                remaining: shield,
            },
        });
        let bolt = put(&mut origin, P0, "Lightning Bolt", Zone::Hand);
        origin.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        for shield_first in [true, false] {
            let mut pilot = origin.clone();
            let mut script = vec![
                Action::CastSpell(bolt),
                Action::ChooseTarget(Target::Object(target)),
            ];
            for action in &script {
                act(&mut pilot, action.clone());
            }
            let mut answers = 0usize;
            for _ in 0..8 {
                let decision = advance_until_decision(&mut pilot);
                let action = match decision {
                    Decision::CastSpellOrPass { .. } if !pilot.stack.is_empty() && answers == 0 => {
                        Action::Pass
                    }
                    Decision::CastSpellOrPass { .. } if pilot.stack.is_empty() => break,
                    Decision::ChooseEffectOption { player: P1, .. } => {
                        let Some(PendingEffectChoice::ChooseOption {
                            purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                            ..
                        }) = pilot
                            .engine
                            .pending_effect
                            .as_ref()
                            .unwrap()
                            .choice
                            .as_ref()
                        else {
                            panic!("expected the affected player's replacement order")
                        };
                        assert_eq!(choice.options.len(), 2 - answers);
                        let want_shield = if answers == 0 {
                            shield_first
                        } else {
                            !shield_first
                        };
                        let index = choice
                            .options
                            .iter()
                            .position(|opt| {
                                matches!(opt, PreventionV1::Replacement(_)) == want_shield
                            })
                            .unwrap();
                        answers += 1;
                        Action::ChooseEffectOption(index as u16)
                    }
                    other => panic!("{card} {shield_first} {other:?}"),
                };
                step(&mut pilot, action.clone()).unwrap();
                script.push(action);
            }
            let doubled_first = controller == P0 && !shield_first;
            let used_shield = shield_first || doubled_first;
            let remaining_order = doubled_first || (controller == P1 && shield_first);
            assert_eq!(answers, if remaining_order { 2 } else { 1 });
            assert_eq!(
                pilot.objects.get(target).damage,
                if doubled_first { 3 } else { 0 }
            );
            assert_eq!(pilot.objects.get(bolt).zone, Zone::Graveyard);
            let log = &pilot.engine.event_history;
            assert!(log
                .iter()
                .any(|e| matches!(e, CommittedEvent::CrystalExecutionV1 { .. })));
            assert_eq!(
                log.iter()
                    .any(|e| matches!(e, CommittedEvent::CrystalShieldOperationV1 { .. })),
                used_shield
            );
            assert_eq!(
                log.iter()
                    .any(|e| matches!(e, CommittedEvent::TwinflameReplacementInputV38 { .. })),
                controller == P0
            );
            assert_eq!(
                log.iter()
                    .any(|e| matches!(e, CommittedEvent::TwinflameReplacementOperationV38 { .. })),
                controller == P0
            );
            let (_, late, crossings) = crate::step_bound_v1::sweep_v1::sweep_scripted_crossings(
                origin.clone(),
                &script,
                script.len(),
                0,
            );
            assert!(crossings.iter().any(|c| c.interval == script.len() - 1));
            assert!(late.is_empty(), "{card} {shield_first} {late:?}");
        }
    }
}
