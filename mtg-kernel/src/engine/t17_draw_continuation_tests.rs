use super::*;
use crate::effect::{EffectFrame, EffectTargetSelectionPurpose, PendingEffectChoice};
use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
use crate::eternal_vintage_e7b_v1::E7bChoiceV1;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    put(&mut state, PlayerId::P1, "Island", Zone::Library);
    state
}

fn cast(state: &mut GameState, spell: ObjectId, color: ManaColor, generic: u8) {
    state.players[0].mana_pool[color.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = generic;
    begin_cast(state, PlayerId::P0, spell);
    finalize_cast(state, Vec::new()).unwrap();
}

fn answer_jace_choice(state: &mut GameState, choose_jace: bool) {
    let Some(pending) = state.engine.pending_effect.as_ref() else {
        panic!(
            "draw is suspended: stack {:?}, last events {:?}",
            state
                .stack
                .iter()
                .map(|item| item.source)
                .collect::<Vec<_>>(),
            state
                .engine
                .event_history
                .range_v2(state.engine.event_history.len().saturating_sub(4)..)
        );
    };
    let Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = pending.choice.as_ref()
    else {
        panic!(
            "draw is waiting for its replacement choice: {:?}",
            pending.choice
        );
    };
    assert!(matches!(
        choice.kind,
        E3ChoiceKindV1::E7bV1(E7bChoiceV1::JaceOrHullbreacherV1)
    ));
    if choose_jace {
        let target = choice.candidates[0];
        effect::choose_resumable_target(state, target).unwrap();
    } else {
        effect::finish_resumable_target_selection(state).unwrap();
    }
}

fn replacement_world() -> GameState {
    let mut state = world();
    put(
        &mut state,
        PlayerId::P0,
        "Jace, Wielder of Mysteries",
        Zone::Battlefield,
    );
    put(&mut state, PlayerId::P1, "Hullbreacher", Zone::Battlefield);
    state
}

/// The replacement world with loyalty on Jace: a Jace with no loyalty is
/// put into its owner's graveyard by the next state-based action check, and
/// Hullbreacher's replacement then applies alone, with no choice.
fn draw_boundary_world() -> GameState {
    let mut state = replacement_world();
    let jace = crate::eternal_cards_v1::e3::jace_draw_replacement_source(&state, PlayerId::P0)
        .expect("Jace is on the battlefield");
    crate::planeswalker_v1::add_loyalty_counters(&mut state, jace, 4);
    state
}

fn resolve_draw_at_limit(origin: &GameState) -> GameState {
    let mut control = origin.clone();
    start_at(&mut control, 0);
    assert_eq!(
        resolve_top_of_stack(&mut control),
        ResolutionProgress::Suspended
    );
    let mut at_limit = origin.clone();
    start_at(
        &mut at_limit,
        STEP_BOUND_V1 - steps_since_decision_v1(&control),
    );
    assert_eq!(
        resolve_top_of_stack(&mut at_limit),
        ResolutionProgress::Suspended
    );
    assert_eq!(steps_since_decision_v1(&at_limit), STEP_BOUND_V1);
    assert_eq!(at_limit.engine.halted, None);
    assert!(at_limit.engine.pending_effect.is_some());
    assert_eq!(at_limit.engine.event_history, control.engine.event_history);
    assert_eq!(at_limit.state_hash(), control.state_hash());
    assert_eq!(
        at_limit.diagnostic_state_hash(),
        control.diagnostic_state_hash()
    );
    control
}

fn draw_receipt_boundary(
    origin: &GameState,
    source: ObjectId,
    receipt: &CommittedEvent,
    guarded_sites: &[&str],
) -> GameState {
    assert_ne!(source, ObjectId(0));
    let run = |state: &mut GameState| {
        late_writes_v1::take();
        let result = resolve_top_of_stack(state);
        let writes = late_writes_v1::take();
        if state.engine.event_history.last() == Some(receipt) {
            assert!(
                writes.iter().all(|site| !guarded_sites.contains(site)),
                "{writes:?}"
            );
        }
        result
    };
    let ((below, continued), (crossed, stopped)) =
        around_receipt(origin, run, |event| event == receipt);
    for (world, result) in [(&below, continued), (&crossed, stopped)] {
        assert_eq!(result, ResolutionProgress::Suspended);
        assert_eq!(steps_since_decision_v1(world), STEP_BOUND_V1 + 1);
        assert_eq!(
            world.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, source))
        );
    }
    assert_eq!(crossed.engine.event_history.last(), Some(receipt));
    assert!(crossed.stack.is_empty());
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.eternal_owned_draw_progress_v1.is_none());
    assert_eq!(crossed.objects.len(), origin.objects.len());
    for (after, before) in crossed.players.iter().zip(&origin.players) {
        assert_eq!(after.draws_this_turn, before.draws_this_turn);
        assert_eq!(after.has_lost, before.has_lost);
    }
    below
}

fn check_shuffle_receipts(name: &str, blue: u8, generic: u8) {
    let mut state = draw_boundary_world();
    put(
        &mut state,
        PlayerId::P0,
        "Quantum Riddler",
        Zone::Battlefield,
    );
    put(&mut state, PlayerId::P1, "Plains", Zone::Graveyard);
    let spell = put(&mut state, PlayerId::P0, name, Zone::Hand);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = blue;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = generic;
    begin_cast(&mut state, PlayerId::P0, spell);
    finalize_cast(&mut state, Vec::new()).unwrap();
    let control = resolve_draw_at_limit(&state);
    let receipts: Vec<_> = control
        .engine
        .event_history
        .iter()
        .filter(|event| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::EchoShuffleCommittedV1 { .. }
                | JournalV1::EchoShuffledV1 { first_extra: 1, .. }
                | JournalV1::StartedWithRiddlerV1 { extra: 1, .. }))
        })
        .collect();
    assert_eq!(receipts.len(), 4);
    for receipt in &receipts[..2] {
        assert!(
            matches!(receipt, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::EchoShuffleCommittedV1 { .. }))
        );
    }
    assert_ne!(receipts[0], receipts[1]);
    assert!(
        matches!(receipts[2], CommittedEvent::EternalOwnedDrawV1 { journal }
        if matches!(journal.as_ref(), JournalV1::EchoShuffledV1 { first_extra: 1, .. }))
    );
    assert!(
        matches!(receipts[3], CommittedEvent::EternalOwnedDrawV1 { journal }
        if matches!(journal.as_ref(), JournalV1::StartedWithRiddlerV1 { extra: 1, .. }))
    );
    for pair in receipts.windows(2) {
        let below = draw_receipt_boundary(
            &state,
            spell,
            pair[0],
            &[
                "Echo shuffle receipt",
                "Echo draw replacement count",
                "Echo draw instruction",
            ],
        );
        assert_eq!(below.engine.event_history.last(), Some(pair[1]));
    }
}

#[test]
fn echo_and_timetwister_stop_before_shuffling_the_player_whose_return_crosses() {
    use crate::environment_randomization_v2::PhysicalOwnerV2;
    use crate::step_bound_v1::{
        late_charges_v1,
        receipt_tests_v1::{scoped_watch_move, MOVE_CHARGE},
    };

    let island = card_def::card_id_by_name("Island").unwrap();
    let ordinals = |state: &GameState| {
        let rng = state.environment_randomization_v2().unwrap();
        [PhysicalOwnerV2::P0, PhysicalOwnerV2::P1].map(|owner| rng.next_live_shuffle_ordinal(owner))
    };
    for (name, blue, generic) in [("Echo of Eons", 2, 4), ("Timetwister", 1, 2)] {
        let mut state = GameState::new_from_libraries_environment_v2(
            &[island; 9],
            &[island; 9],
            crate::rl::card_name,
            17,
        );
        state.step = Step::Main1;
        let first = put(&mut state, PlayerId::P0, "Forest", Zone::Hand);
        let second = put(&mut state, PlayerId::P1, "Swamp", Zone::Graveyard);
        let spell = put(&mut state, PlayerId::P0, name, Zone::Hand);
        state.players[0].mana_pool[ManaColor::U.pool_index()] = blue;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = generic;
        begin_cast(&mut state, PlayerId::P0, spell);
        finalize_cast(&mut state, Vec::new()).unwrap();
        for _ in 0..2 {
            issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        }
        assert_eq!(ordinals(&state), [0, 0]);
        for (owner, card, from, expected_ordinals) in [
            (PlayerId::P0, first, Zone::Hand, [0, 0]),
            (PlayerId::P1, second, Zone::Graveyard, [1, 0]),
        ] {
            let run = |prior| {
                let mut branch = state.clone();
                start_at(&mut branch, prior);
                let _watch = scoped_watch_move(card, from, Zone::Library);
                late_charges_v1::take();
                let decision = advance_until_decision_in_driver_v1(&mut branch);
                let receipt = MOVE_CHARGE.take().expect("card returned to its library");
                assert!(late_charges_v1::take().is_empty());
                (branch, decision, receipt)
            };
            let (control, priority, (ordinal, crossed)) = run(0);
            assert!(matches!(priority, Decision::CastSpellOrPass { .. }));
            assert!(!crossed);
            let total = steps_since_decision_v1(&control);
            assert!((1..total).contains(&ordinal));
            let (fit, finished, _) = run(STEP_BOUND_V1 - total);
            assert_eq!(finished, priority);
            assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
            assert_eq!(ordinals(&fit), [1, 1]);
            assert!(fit.players.iter().all(|player| player.hand.len() == 7));

            let (_, _, receipt) = run(STEP_BOUND_V1 - ordinal);
            assert_eq!(receipt, (STEP_BOUND_V1, false));
            let (mut stopped, decision, receipt) = run(STEP_BOUND_V1 + 1 - ordinal);
            assert_eq!(receipt, (STEP_BOUND_V1 + 1, true));
            assert_eq!(steps_since_decision_v1(&stopped), STEP_BOUND_V1 + 1);
            assert_eq!(ordinals(&stopped), expected_ordinals);
            assert_eq!(stopped.objects.get(card).zone, Zone::Library);
            let preserved: Vec<_> = stopped.players[owner.index()]
                .library
                .iter()
                .copied()
                .filter(|object| *object != card)
                .collect();
            assert_eq!(preserved, state.players[owner.index()].library);
            if owner == PlayerId::P0 {
                assert_eq!(stopped.objects.get(second).zone, Zone::Graveyard);
                assert_eq!(stopped.players[1].library, state.players[1].library);
            }
            for (before, after) in state.players.iter().zip(&stopped.players) {
                assert_eq!(after.draws_this_turn, before.draws_this_turn);
            }
            assert!(matches!(stopped.engine.event_history.last(),
                Some(CommittedEvent::ZoneChange { object, from: old, to: Zone::Library, .. })
                if (*object, *old) == (card, from)));
            let terminal = Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: spell,
            };
            assert_eq!(decision, terminal);
            assert_eq!(
                stopped.engine.event_history.step_budget_v1().halt_source,
                Some(spell)
            );
            let history_len = stopped.engine.event_history.len();
            assert_eq!(advance_until_decision(&mut stopped), terminal);
            assert_eq!(stopped.engine.event_history.len(), history_len);
            assert!(late_charges_v1::take().is_empty());
        }
    }
}

#[test]
fn echo_of_eons_shuffle_receipts_stop_before_the_next_receipt_or_draw() {
    check_shuffle_receipts("Echo of Eons", 2, 4);
}

#[test]
fn timetwister_shuffle_receipts_stop_before_the_next_receipt_or_draw() {
    check_shuffle_receipts("Timetwister", 1, 2);
}

#[test]
fn kaito_conditional_draw_stops_at_its_staging_and_generated_receipts() {
    let mut state = draw_boundary_world();
    let kaito = put(
        &mut state,
        PlayerId::P0,
        "Kaito, Bane of Nightmares",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, kaito, 4);
    event::propose_and_commit(&mut state, event::ProposedEvent::life_loss(PlayerId::P1, 2));
    begin_activation(&mut state, PlayerId::P0, kaito, 1);
    finalize_activation(&mut state);
    let control = resolve_draw_at_limit(&state);
    let receipts: Vec<_> = control.engine.event_history.iter().filter(|event| {
        matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::StandardStagedDrawV1 { drawer: PlayerId::P0, count: 1, .. }
                | JournalV1::GeneratedDrawV1 { .. }))
    }).collect();
    let [staging, generated] = receipts.as_slice() else {
        panic!("expected Kaito's staging and generated-draw receipts");
    };
    let guarded = [
        "generated draw replacement lookup",
        "standard draw follow-up frames",
    ];
    let below = draw_receipt_boundary(&state, kaito, staging, &guarded);
    assert_eq!(below.engine.event_history.last(), Some(*generated));
    // After the generated receipt the next charge runs the queued draw frame.
    let below = draw_receipt_boundary(&state, kaito, generated, &guarded);
    assert_eq!(below.engine.event_history.last(), Some(*generated));
}

#[test]
fn brainstorm_miracle_receipt_stops_before_staging_its_remainder() {
    let mut state = world();
    let brain = put(&mut state, PlayerId::P0, "Brainstorm", Zone::Hand);
    assert_ne!(brain, ObjectId(0));
    let fanatic = put(
        &mut state,
        PlayerId::P0,
        "Metamorphosis Fanatic",
        Zone::Library,
    );
    cast(&mut state, brain, ManaColor::U, 0);

    let ((below, (continued, _)), (crossed, (stopped, writes))) = around_receipt(
        &state,
        |state| {
            late_writes_v1::take();
            let progress = resolve_top_of_stack(state);
            (progress, late_writes_v1::take())
        },
        |event| {
            matches!(event, CommittedEvent::MiracleDrawSuspendedV1 { drawn, remaining: 2, .. }
                if drawn.object == fanatic)
        },
    );
    assert_eq!(continued, ResolutionProgress::Suspended);
    assert!(matches!(
        below.engine.pending_effect.unwrap().frames.last(),
        Some(EffectFrame::MiracleDrawRemainderV1 { remaining: 2, .. })
    ));
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.stack.is_empty());
    assert!(!writes.contains(&"miracle remainder frame"), "{writes:?}");
    assert_eq!(crossed.objects.get(fanatic).zone, Zone::Hand);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, brain))
    );
}

#[test]
fn frog_owned_draw_start_stops_before_progress_and_choice() {
    let (state, frog) = frog_trigger();

    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(journal.as_ref(), JournalV1::Started(_)))
    });
    assert!(below.eternal_owned_draw_progress_v1.is_some());
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(crossed.eternal_owned_draw_progress_v1.is_none());
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.stack.is_empty());
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, frog))
    );
}

#[test]
fn frog_owned_draw_completion_keeps_progress_when_its_receipt_crosses() {
    let (mut state, frog) = frog_trigger();
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    answer_jace_choice(&mut state, false);
    let initial_progress = state.eternal_owned_draw_progress_v1.expect("started draw");
    let ((below, _), (crossed, stopped)) =
        around_receipt(&state, resume_owned_pending_effect, |event| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::Completed { ordinal: 0, .. }))
        });
    assert!(below.eternal_owned_draw_progress_v1.is_none());
    assert_eq!(
        crossed.eternal_owned_draw_progress_v1,
        Some(initial_progress)
    );
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: frog
        })
    );
}

fn frog_trigger() -> (GameState, ObjectId) {
    let mut state = draw_boundary_world();
    let frog = put(&mut state, PlayerId::P0, "Psychic Frog", Zone::Battlefield);
    assert_ne!(frog, ObjectId(0));
    state.step = Step::DeclareAttackers;
    apply_declare_attackers(&mut state, vec![frog]).unwrap();
    state.step = Step::CombatDamage;
    deal_combat_damage(&mut state);
    collect_and_queue_triggers(&mut state);
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(state.stack.last().unwrap().source, frog);
    (state, frog)
}

#[test]
fn fear_draw_answer_receipt_stops_before_jace_draw_commit() {
    let mut state = draw_boundary_world();
    let fear = put(&mut state, PlayerId::P0, "Fear of Missing Out", Zone::Hand);
    let discard = put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    cast(&mut state, fear, ManaColor::R, 1);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    collect_and_queue_triggers(&mut state);
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    issue_and_step_for_test(&mut state, Action::Discard(vec![discard])).unwrap();
    answer_jace_choice(&mut state, true);

    let ((below, _), (crossed, stopped)) =
        around_receipt(&state, resume_owned_pending_effect, |event| {
            matches!(event, CommittedEvent::ResolutionDrawChoiceAnsweredV1 { .. })
        });
    assert!(below.players[1].has_lost);
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: fear
        })
    );
    assert!(!crossed.players[1].has_lost);
}

#[test]
fn legacy_brainstorm_offer_stops_before_recording_draw_attempt() {
    let mut state = draw_boundary_world();
    put(
        &mut state,
        PlayerId::P0,
        "Quantum Riddler",
        Zone::Battlefield,
    );
    for _ in 0..2 {
        put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    }
    let brainstorm = put(&mut state, PlayerId::P0, "Brainstorm", Zone::Hand);
    cast(&mut state, brainstorm, ManaColor::U, 0);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    // Released saves used the same offer without its generated-draw journal.
    state.engine.event_history.retain(|event| {
        !matches!(event,
        CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::GeneratedDrawV1 { .. }))
    });
    answer_jace_choice(&mut state, false);

    let ((below, _), (crossed, (stopped, writes))) = around_receipt(
        &state,
        |state| {
            late_writes_v1::take();
            let stopped = resume_owned_pending_effect(state);
            (stopped, late_writes_v1::take())
        },
        |event| matches!(event, CommittedEvent::ResolutionDrawChoiceOfferedV1 { .. }),
    );
    // The draw attempt's history scans do not run after the offer crossed
    // (a42db810a returns the offer push's crossing).
    assert!(!writes.contains(&"staged draw attempt scan"), "{writes:?}");
    let attempted = |state: &GameState| {
        state.engine.event_history.iter().any(|event| {
            matches!(event,
        CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::DrawAttemptV1 { .. }))
        })
    };
    assert!(attempted(&below));
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: brainstorm
        })
    );
    assert!(!attempted(&crossed));
}

#[test]
fn copter_wait_receipt_stops_before_installing_discard() {
    let mut state = world();
    let copter = put(
        &mut state,
        PlayerId::P0,
        "Smuggler's Copter",
        Zone::Battlefield,
    );
    let elf = put(
        &mut state,
        PlayerId::P0,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    let fanatic = put(
        &mut state,
        PlayerId::P0,
        "Metamorphosis Fanatic",
        Zone::Library,
    );
    begin_activation(&mut state, PlayerId::P0, copter, 0);
    choose_crew_member(&mut state, Target::Object(elf)).unwrap();
    finish_crew(&mut state).unwrap();
    finalize_activation(&mut state);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );

    state.step = Step::DeclareAttackers;
    apply_declare_attackers(&mut state, vec![copter]).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(1)).unwrap();
    assert!(
        matches!(advance_until_decision(&mut state), Decision::ChooseEffectOption { source, .. } if source == fanatic)
    );
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(0)).unwrap();

    let ((below, _), (crossed, stopped)) =
        around_receipt(&state, resume_owned_pending_effect, |event| {
            matches!(event, CommittedEvent::ResolutionDiscardWaitsV1 { .. })
        });
    assert!(below.engine.pending_discard.is_some());
    assert!(crossed.engine.pending_discard.is_none());
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.stack.is_empty());
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: copter
        })
    );
}

#[test]
fn shanna_payment_crossing_stops_before_dredge_lookup() {
    use crate::step_bound_v1::{late_charges_v1, late_reads_v1};

    let mut state = world();
    state.step = Step::Main2;
    let player = PlayerId::P0;
    let shanna = put(
        &mut state,
        player,
        "Shanna, Purifying Blade",
        Zone::Battlefield,
    );
    let forest = put(&mut state, player, "Forest", Zone::Battlefield);
    let thug = put(&mut state, player, "Golgari Thug", Zone::Graveyard);
    for _ in 0..4 {
        put(&mut state, player, "Island", Zone::Library);
    }
    event::propose_and_commit(&mut state, event::ProposedEvent::life_gain(player, 1));
    for _ in 0..30 {
        match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => step(&mut state, Action::Pass).unwrap(),
            Decision::ChooseEffectOption {
                source,
                option_count: 2,
                ..
            } if source == shanna => break,
            other => panic!("unexpected Shanna decision: {other:?}"),
        }
    }
    step(&mut state, Action::ChooseEffectOption(1)).unwrap();
    assert!(!state.objects.get(forest).tapped);

    let mut control = state.clone();
    start_at(&mut control, 0);
    assert_eq!(resume_owned_pending_effect(&mut control), None);
    assert_eq!(control.engine.halted, None);
    assert!(control.objects.get(forest).tapped);
    assert_eq!(control.players[0].mana_pool, state.players[0].mana_pool);
    assert!(matches!(
        control.engine.pending_effect.as_ref().and_then(|pending| pending.choice.as_ref()),
        Some(PendingEffectChoice::SelectTargets {
            purpose: EffectTargetSelectionPurpose::EternalV1 { choice }, ..
        }) if matches!(choice.kind, E3ChoiceKindV1::E7bV1(E7bChoiceV1::DredgeV1))
            && choice.candidates == [Target::Object(thug)]
    ));
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - steps_since_decision_v1(&control));
    assert_eq!(resume_owned_pending_effect(&mut fit), None);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, control);

    // The crossing event stands. Mana added by the crossing is still unspent.
    for (receipt, green) in [
        (CommittedEvent::Tap { object: forest }, 0),
        (
            CommittedEvent::ManaAdded {
                player,
                colors: vec![ManaColor::G],
            },
            1,
        ),
    ] {
        let (_, (crossed, (decision, reads, writes, charges))) = around_receipt(
            &state,
            |state| {
                late_reads_v1::take();
                late_writes_v1::take();
                late_charges_v1::take();
                let decision = resume_owned_pending_effect(state);
                (
                    decision,
                    late_reads_v1::take(),
                    late_writes_v1::take(),
                    late_charges_v1::take(),
                )
            },
            |event| event == &receipt,
        );
        assert_eq!(
            decision,
            Some(Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: shanna,
            })
        );
        assert_eq!(
            crossed.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, shanna))
        );
        assert_eq!(crossed.engine.event_history.last(), Some(&receipt));
        assert!(crossed.objects.get(forest).tapped);
        assert_eq!(
            crossed.players[0].mana_pool[ManaColor::G.pool_index()],
            green
        );
        assert_eq!(crossed.players[0].library, state.players[0].library);
        assert!(crossed.engine.pending_effect.is_none());
        assert!(crossed.eternal_owned_draw_progress_v1.is_none());
        assert!(reads.is_empty(), "{reads:?}");
        assert!(writes.is_empty(), "{writes:?}");
        assert!(charges.is_empty(), "{charges:?}");
    }
}
