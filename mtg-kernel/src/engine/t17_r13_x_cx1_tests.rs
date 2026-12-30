use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const SPIRIT: &str = "White Flying Spirit Token";
const REBEL: &str = "Rebel Token";
const ELEMENTAL: &str = "1/1 red Elemental Token";

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    // Keep the resolving source distinct from the no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn pass_for_resolution(state: &mut GameState, source: ObjectId, kind: StackItemKind) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(
        state.stack.last().map(|item| (item.source, item.kind)),
        Some((source, kind))
    );
    for _ in 0..2 {
        issue_and_step_for_test(state, Action::Pass).unwrap();
    }
    assert_eq!(state.engine.priority_passes, [true, true]);
}

fn pass_for_creature_entry(state: &mut GameState, name: &str, color: ManaColor) -> ObjectId {
    let source = put(state, P0, name, Zone::Hand);
    state.players[P0.index()].mana_pool[color.pool_index()] = 2;
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(state, Action::CastSpell(source)).unwrap();
    pass_for_resolution(state, source, StackItemKind::Spell);
    pass_for_resolution(state, source, StackItemKind::TriggeredAbility);
    source
}

fn at_bound(
    state: &GameState,
    source: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    at_bound_with_decision(state, source, receipt, |decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
    })
}

/// Keeps the whole advance's meter visible. The exact fit reaches the
/// expected decision, and `around_receipt` checks the event prefix at 65,537.
fn at_bound_with_decision(
    state: &GameState,
    source: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
    expected: impl FnOnce(&Decision) -> bool,
) -> (GameState, GameState) {
    assert_ne!(source, ObjectId(0));
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let ready = advance_until_decision_in_driver_v1(&mut pilot);
    assert!(expected(&ready), "unexpected exact-fit decision: {ready:?}");
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost), "fixture cost: {cost}");

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(advance_until_decision_in_driver_v1(&mut fit), ready);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.engine.event_history, pilot.engine.event_history);

    let (_, (crossed, (stopped, charges, work))) = around_receipt(
        state,
        |scene| {
            late_charges_v1::take();
            late_writes_v1::take();
            let decision = advance_until_decision_in_driver_v1(scene);
            (decision, late_charges_v1::take(), late_writes_v1::take())
        },
        receipt,
    );
    assert_eq!(
        stopped,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    assert!(
        charges.is_empty(),
        "charges after the crossing: {charges:?}"
    );
    assert!(work.is_empty(), "work after the crossing: {work:?}");
    (fit, crossed)
}

fn token_created(name: &str) -> impl Fn(&CommittedEvent) -> bool {
    let def = card_def::card_id_by_name(name).expect("fixture token");
    move |event| {
        matches!(event, CommittedEvent::CreateToken { token_def, controller: P0, .. }
            if *token_def == def)
    }
}

fn tokens(state: &GameState, name: &str) -> Vec<ObjectId> {
    let def = card_def::card_id_by_name(name).expect("fixture token");
    state.players[P0.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&id| state.objects.get(id).card_def == def)
        .collect()
}

fn first_discard(cards: [ObjectId; 2]) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Hand, to: Zone::Graveyard, .. }
            if cards.contains(object))
    }
}

fn pick_discards(state: &mut GameState, cards: [ObjectId; 2]) {
    for card in cards {
        let target = Target::Object(card);
        assert!(matches!(
            advance_until_decision(state),
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&target)
        ));
        step(state, Action::ChooseEffectTarget(target)).unwrap();
    }
}

/// The next advance discards the whole hand or resumes after both picks.
fn epiphany_ready(choose_discards: bool) -> (GameState, ObjectId, [ObjectId; 2]) {
    let mut state = world();
    let drawn = ["Plains", "Gurmag Angler"].map(|name| put(&mut state, P0, name, Zone::Library));
    if choose_discards {
        put(&mut state, P0, "Island", Zone::Hand);
    }
    let source = put(&mut state, P0, "Occult Epiphany", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    match advance_until_decision(&mut state) {
        Decision::ChooseEffectOption { option_count, .. } => assert!(option_count > 2),
        Decision::ChooseFullRangeCastXValueV59 { spell, .. } => assert_eq!(spell, source),
        other => panic!("expected Occult Epiphany's X choice: {other:?}"),
    }
    step(&mut state, Action::ChooseEffectOption(2)).unwrap();
    pass_for_resolution(&mut state, source, StackItemKind::Spell);
    if choose_discards {
        pick_discards(&mut state, drawn);
    }
    (state, source, drawn)
}

#[test]
fn occult_epiphany_discard_crossing_stops_before_spirit_setup() {
    for choose_discards in [false, true] {
        let (state, source, drawn) = epiphany_ready(choose_discards);
        let (fit, crossed) = at_bound(&state, source, first_discard(drawn));
        assert_eq!(fit.objects.get(source).zone, Zone::Graveyard);
        assert_eq!(tokens(&fit, SPIRIT).len(), 2);
        assert!(tokens(&crossed, SPIRIT).is_empty());
    }
}

#[test]
fn occult_epiphany_first_spirit_crossing_stops_before_next_type() {
    for choose_discards in [false, true] {
        let (state, source, _) = epiphany_ready(choose_discards);
        let (fit, crossed) = at_bound(&state, source, token_created(SPIRIT));
        assert_eq!(fit.objects.get(source).zone, Zone::Graveyard);
        assert_eq!(tokens(&fit, SPIRIT).len(), 2);
        assert_eq!(tokens(&crossed, SPIRIT).len(), 1);
    }
}

#[test]
fn otharri_first_rebel_crossing_stops_before_next_experience_counter() {
    use crate::eternal_cube_c5b_v1::{c5b_state, experience_counters};

    let mut state = world();
    state.step = Step::DeclareAttackers;
    let source = put(&mut state, P0, "Otharri, Suns' Glory", Zone::Battlefield);
    c5b_state(&mut state).experience[P0.index()] = 1;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::DeclareAttackers { eligible, .. } if eligible.contains(&source)
    ));
    step(&mut state, Action::DeclareAttackers(vec![source])).unwrap();
    pass_for_resolution(&mut state, source, StackItemKind::TriggeredAbility);
    let (fit, crossed) = at_bound(&state, source, token_created(REBEL));

    let rebels = tokens(&fit, REBEL);
    assert_eq!(rebels.len(), 2);
    for rebel in rebels {
        assert!(fit.objects.get(rebel).tapped);
        assert!(fit.engine.combat.attackers.contains(&rebel));
    }
    assert_eq!(experience_counters(&fit, P0), 2);
    assert_eq!(experience_counters(&crossed, P0), 2);
    assert_eq!(tokens(&crossed, REBEL).len(), 1);
}

#[test]
fn seasoned_pyromancer_first_elemental_crossing_stops_before_next_token() {
    let mut state = world();
    put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P0, "Forest", Zone::Library);
    let source = pass_for_creature_entry(&mut state, "Seasoned Pyromancer", ManaColor::R);
    let (fit, crossed) = at_bound(&state, source, token_created(ELEMENTAL));

    assert_eq!(fit.players[P0.index()].hand.len(), 2);
    assert_eq!(tokens(&fit, ELEMENTAL).len(), 2);
    assert_eq!(tokens(&crossed, ELEMENTAL).len(), 1);
}

fn cryomancer_before_stun() -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = world();
    put(&mut state, P0, "Lightning Bolt", Zone::Library);
    put(&mut state, P0, "Llanowar Elves", Zone::Library);
    let first = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let source = pass_for_creature_entry(&mut state, "Seasoned Cryomancer", ManaColor::U);
    for target in [first, second].map(Target::Object) {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target)
        ));
        step(&mut state, Action::ChooseTarget(target)).unwrap();
    }
    pass_for_resolution(&mut state, source, StackItemKind::TriggeredAbility);
    assert_eq!(
        state.stack.last().unwrap().targets.as_slice(),
        &[Target::Object(first), Target::Object(second)]
    );
    (state, source, first, second)
}

#[test]
fn seasoned_cryomancer_first_tap_crossing_stops_before_counters_and_next_target() {
    let (state, source, first, second) = cryomancer_before_stun();
    let tap = |event: &CommittedEvent| matches!(event, CommittedEvent::Tap { object } if *object == first);
    let (fit, crossed) = at_bound(&state, source, tap);

    for target in [first, second] {
        assert!(fit.objects.get(target).tapped);
        assert_eq!(fit.objects.get(target).counters.stun, 1);
        assert_eq!(crossed.objects.get(target).counters.stun, 0);
    }
    assert!(crossed.objects.get(first).tapped);
    assert!(!crossed.objects.get(second).tapped);
}

#[test]
fn seasoned_cryomancer_second_tap_crossing_keeps_only_the_first_stun_counter() {
    let (state, source, first, second) = cryomancer_before_stun();
    // Stun counters have no receipt, so cross on the next target's tap.
    let tap = |event: &CommittedEvent| matches!(event, CommittedEvent::Tap { object } if *object == second);
    let (fit, crossed) = at_bound(&state, source, tap);

    for target in [first, second] {
        assert!(fit.objects.get(target).tapped);
        assert!(crossed.objects.get(target).tapped);
        assert_eq!(fit.objects.get(target).counters.stun, 1);
    }
    assert_eq!(crossed.objects.get(first).counters.stun, 1);
    assert_eq!(crossed.objects.get(second).counters.stun, 0);
}

fn assert_c6b_discard_stopped(before: &GameState, crossed: &GameState, cards: [ObjectId; 2]) {
    assert!(
        crossed
            .eternal_v1
            .as_ref()
            .is_none_or(|eternal| eternal.c6b.discarded_nonlands.is_empty()),
        "the discard crossing leaves no nonland count"
    );
    assert!(
        crossed.engine.pending_triggers.is_empty(),
        "the discard crossing queues no trigger"
    );
    assert!(crossed.stack.is_empty());
    assert_eq!(
        crossed.players[P0.index()].library,
        before.players[P0.index()].library,
        "the discard crossing is followed by no draw"
    );
    assert_eq!(
        cards
            .iter()
            .filter(|&&card| crossed.objects.get(card).zone == Zone::Graveyard)
            .count(),
        1,
        "only the crossing discard moves a card"
    );
}

#[test]
fn seasoned_pyromancer_discard_crossing_stops_before_nonland_record_and_draw() {
    let mut state = world();
    let cards =
        ["Lightning Bolt", "Llanowar Elves"].map(|name| put(&mut state, P0, name, Zone::Hand));
    put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P0, "Forest", Zone::Library);
    let source = pass_for_creature_entry(&mut state, "Seasoned Pyromancer", ManaColor::R);
    let (fit, crossed) = at_bound(&state, source, first_discard(cards));

    assert!(fit.players[P0.index()].library.is_empty());
    assert_eq!(fit.players[P0.index()].hand.len(), 2);
    assert_eq!(tokens(&fit, ELEMENTAL).len(), 2);
    assert_c6b_discard_stopped(&state, &crossed, cards);
    assert!(tokens(&crossed, ELEMENTAL).is_empty());
}

#[test]
fn seasoned_cryomancer_discard_crossing_stops_before_reflexive_trigger() {
    let mut state = world();
    let cards =
        ["Lightning Bolt", "Llanowar Elves"].map(|name| put(&mut state, P0, name, Zone::Library));
    let top_after_draw = put(&mut state, P0, "Plains", Zone::Library);
    let keep = put(&mut state, P0, "Island", Zone::Hand);
    let source = pass_for_creature_entry(&mut state, "Seasoned Cryomancer", ManaColor::U);
    // The entry's draws precede the discard offer and the measured advance.
    pick_discards(&mut state, cards);
    assert_eq!(state.players[P0.index()].library, vec![top_after_draw]);
    let (fit, crossed) = at_bound_with_decision(&state, source, first_discard(cards), |ready| {
        matches!(ready, Decision::ChooseTargets { player: P0, spell, remaining: 2, can_finish: true, .. }
            if *spell == source)
    });

    assert!(fit.engine.pending_effect.is_none());
    assert_eq!(fit.engine.pending_triggers.len(), 1);
    assert_eq!(fit.players[P0.index()].hand, vec![keep]);
    assert_c6b_discard_stopped(&state, &crossed, cards);
}

#[test]
fn floodpits_drowner_tap_crossing_stops_before_stun_counter() {
    let mut state = world();
    let target = put(&mut state, P1, "Cenote Scout", Zone::Battlefield);
    let source = put(&mut state, P0, "Floodpits Drowner", Zone::Hand);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    pass_for_resolution(&mut state, source, StackItemKind::Spell);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets == vec![Target::Object(target)]
    ));
    step(&mut state, Action::ChooseTarget(Target::Object(target))).unwrap();
    pass_for_resolution(&mut state, source, StackItemKind::TriggeredAbility);
    assert!(!state.objects.get(target).tapped);
    let (fit, crossed) = at_bound(
        &state,
        source,
        |event| matches!(event, CommittedEvent::Tap { object } if *object == target),
    );
    assert!(fit.objects.get(target).tapped);
    assert_eq!(fit.objects.get(target).counters.stun, 1);
    assert!(crossed.objects.get(target).tapped);
    assert_eq!(crossed.objects.get(target).counters.stun, 0);
}

#[test]
fn floodpits_drowner_move_crossings_stop_before_any_owner_shuffles() {
    use crate::environment_randomization_v2::PhysicalOwnerV2;
    use crate::step_bound_v1::{
        late_reads_v1,
        receipt_tests_v1::{scoped_watch_move, MOVE_CHARGE},
    };

    let ordinals = |state: &GameState| {
        let rng = state.environment_randomization_v2().unwrap();
        [PhysicalOwnerV2::P0, PhysicalOwnerV2::P1].map(|owner| rng.next_live_shuffle_ordinal(owner))
    };
    let island = card_def::card_id_by_name("Island").unwrap();
    for (owner, expected) in [(P0, [1, 0]), (P1, [1, 1])] {
        let mut state = GameState::new_from_libraries_environment_v2(
            &[island; 3],
            &[island; 3],
            crate::rl::card_name,
            17,
        );
        state.step = Step::Main1;
        let source = put(&mut state, P0, "Floodpits Drowner", Zone::Battlefield);
        let target = put(&mut state, owner, "Cenote Scout", Zone::Battlefield);
        state.objects.get_mut(target).counters.stun = 1;
        state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets == vec![Target::Object(target)]
        ));
        step(&mut state, Action::ChooseTarget(Target::Object(target))).unwrap();
        pass_for_resolution(&mut state, source, StackItemKind::ActivatedAbility);
        assert!(state.objects.get(source).tapped);
        assert!(state.players[0].mana_pool.iter().all(|&mana| mana == 0));
        assert_eq!(ordinals(&state), [0, 0]);

        // Observe the move even when the staged transaction rolls back.
        let run = |card, spent| {
            let mut branch = state.clone();
            start_at(&mut branch, spent);
            let _watch = scoped_watch_move(card, Zone::Battlefield, Zone::Library);
            late_charges_v1::take_crossings();
            late_charges_v1::take();
            late_reads_v1::take();
            late_writes_v1::take();
            let decision = advance_until_decision_in_driver_v1(&mut branch);
            let count = steps_since_decision_v1(&branch);
            assert_eq!(
                late_charges_v1::take_crossings(),
                u64::from(count > STEP_BOUND_V1)
            );
            assert!(late_charges_v1::take().is_empty());
            assert!(late_reads_v1::take().is_empty());
            assert!(late_writes_v1::take().is_empty());
            (branch, decision, MOVE_CHARGE.get())
        };
        let (pilot, priority, first) = run(target, 0);
        assert!(matches!(priority, Decision::CastSpellOrPass { .. }));
        assert_eq!(ordinals(&pilot), expected);
        assert!(pilot.players[0].library.contains(&source));
        assert!(pilot.players[owner.index()].library.contains(&target));
        let total = steps_since_decision_v1(&pilot);
        let (fit, finished, _) = run(source, STEP_BOUND_V1 - total);
        assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
        assert_eq!(finished, priority);
        assert_eq!(ordinals(&fit), expected);
        assert_eq!(fit, pilot);

        let (first, target_crossed) = first.unwrap();
        let (second, source_crossed) = run(source, 0).2.unwrap();
        assert!(!target_crossed && !source_crossed && first < second);
        for (card, ordinal) in [(target, first), (source, second)] {
            // A later charge can still halt after this move fits exactly.
            let (_, _, receipt) = run(card, STEP_BOUND_V1 - ordinal);
            assert_eq!(receipt, Some((STEP_BOUND_V1, false)));
            let spent = STEP_BOUND_V1 + 1 - ordinal;
            let (crossed, stop, receipt) = run(card, spent);
            assert_eq!(receipt, Some((STEP_BOUND_V1 + 1, true)));
            assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
            assert_eq!(
                stop,
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    source,
                }
            );
            assert_eq!(ordinals(&crossed), [0, 0]);
            for player in [P0, P1] {
                let p = player.index();
                assert_eq!(crossed.players[p].library, state.players[p].library);
            }
            for id in [source, target] {
                assert_eq!(crossed.objects.get(id), state.objects.get(id));
            }
            if card == target {
                // Watch the same crossing for a source move inside the discarded copy.
                assert_eq!(run(source, spent).2, None);
            }
        }
    }
}
