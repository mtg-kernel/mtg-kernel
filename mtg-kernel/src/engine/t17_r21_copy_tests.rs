#![cfg(feature = "eternal-fixtures")]
//! Round 21 (Astra A1): a copy transaction's staged creation charge is
//! carried back on every exit. Each witness goes through the driver
//! (`step` and `advance_until_decision`) around the copy's creation record:
//!
//! - exact fit: the last creation record is the interval's 65,536th step,
//!   and every copy is made;
//! - first crossing: that record is step 65,537. The driver returns the
//!   bound halt naming the resolving item, its recorded count is the bound
//!   plus one (the staged work reached the live meter), the transaction is
//!   rolled back (no copy, no creation record, and the history ends where the
//!   transaction began), and nothing runs after it. The run makes exactly one
//!   crossing charge: a crossing dropped with the staged world lets the
//!   program run on and cross again on the live world, with the same halt,
//!   source and count (round 20's Lutri step).
//!
//! The Storm witnesses make two copies and also cross at the first copy's
//! record, so a crossing on the later copy keeps the earlier copy's charge.

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_reads_v1, late_writes_v1, take_driver_counts_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    // Keep every tested source distinct from the no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

/// The answer's world and decision with `steps` already spent in the
/// interval, the meter set as the round-19 witnesses set it.
fn answer_at(origin: &GameState, steps: u64, answer: &Action) -> (GameState, Decision) {
    let mut state = origin.clone();
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = steps;
    state.engine.event_history.set_step_budget_v1(budget);
    step(&mut state, answer.clone()).unwrap();
    let decision = advance_until_decision(&mut state);
    (state, decision)
}

fn copy_records(state: &GameState, from: usize) -> usize {
    state
        .engine
        .event_history
        .range_v2(from..state.engine.event_history.len())
        .iter()
        .filter(|event| matches!(event, CommittedEvent::SpellCopyCreatedV1 { .. }))
        .count()
}

fn copies_on_stack(state: &GameState) -> usize {
    state.stack.iter().filter(|item| item.is_copy).count()
}

/// The exact fit and the crossings at the copy transaction's creation
/// records. `copies` records commit together; with `remaining` steps left
/// before the bound, the `remaining + 1`th charge of the answer crosses.
/// The least `remaining` at which every record survives puts the last
/// record at the bound exactly; one step less crosses at it, and `copies`
/// steps less crosses at the first record.
fn assert_copy_records_carried(
    origin: &GameState,
    answer: Action,
    copies: usize,
    resolving: ObjectId,
) -> GameState {
    let from = origin.engine.event_history.len();
    let made = |remaining: u64| {
        let (state, _) = answer_at(origin, STEP_BOUND_V1 - remaining, &answer);
        copy_records(&state, from) == copies
    };
    assert!(
        made(256),
        "the answer makes {copies} copies within 256 steps"
    );
    let fit = (0..=256u64)
        .find(|&remaining| made(remaining))
        .expect("an allowance that makes every copy");
    assert!(
        fit >= copies as u64,
        "the copy records follow at least the answer's first charge"
    );

    // Exact fit: the last record is step 65,536; every copy is made. The
    // interval may still run out later, after the copies: then the run
    // crosses there, once.
    late_charges_v1::take_crossings();
    let (fitted, fitted_stop) = answer_at(origin, STEP_BOUND_V1 - fit, &answer);
    let fitted_crossings = late_charges_v1::take_crossings();
    assert_eq!(copy_records(&fitted, from), copies);
    let fitted_ran_out = matches!(
        fitted_stop,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            ..
        }
    );
    assert_eq!(
        fitted_crossings,
        u64::from(fitted_ran_out),
        "the exact fit crosses once if its interval runs out after the copies, else never"
    );
    // Where the copy transaction's first record sits in the fitted history.
    let transaction_start = from
        + fitted
            .engine
            .event_history
            .range_v2(from..fitted.engine.event_history.len())
            .iter()
            .position(|event| matches!(event, CommittedEvent::SpellCopyCreatedV1 { .. }))
            .expect("the fitted answer records its copies");

    // First crossing at each record: the last, and (with two copies) the
    // first. The bound halt names the resolving item; the driver recorded
    // the crossing charge, so the staged work reached the live meter; the
    // transaction is rolled back; nothing runs after the crossing.
    let mut crossings = vec![fit - 1];
    if copies > 1 {
        crossings.push(fit - copies as u64);
    }
    for remaining in crossings {
        take_driver_counts_v1();
        late_charges_v1::take();
        late_charges_v1::take_crossings();
        late_reads_v1::take();
        late_writes_v1::take();
        let (crossed, stop) = answer_at(origin, STEP_BOUND_V1 - remaining, &answer);
        let crossing_charges = late_charges_v1::take_crossings();
        let late_charges = late_charges_v1::take();
        let late_reads = late_reads_v1::take();
        let late_writes = late_writes_v1::take();
        assert_eq!(
            stop,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: resolving,
            },
            "a crossing {remaining} steps before the bound"
        );
        assert_eq!(
            crossed.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, resolving))
        );
        assert_eq!(
            take_driver_counts_v1().last().copied(),
            Some(STEP_BOUND_V1 + 1),
            "the driver counted the staged crossing charge"
        );
        // The count above holds for any crossing. The crossing is the
        // copy's own only if it is the run's one crossing charge: a crossing
        // dropped with the staged world is followed by a second one on the
        // live world.
        assert_eq!(
            crossing_charges, 1,
            "the run crosses once, at the copy's record"
        );
        assert_eq!(copy_records(&crossed, from), 0);
        assert_eq!(copies_on_stack(&crossed), copies_on_stack(origin));
        // The transaction rolled back: the history ends exactly where it
        // began. This alone does not show the crossing is the copy's own: a
        // dropped staged crossing followed by a live one at a charge that
        // writes no record leaves the same history (round 20's Lutri step).
        // The crossing count above does.
        assert_eq!(
            crossed.engine.event_history.len(),
            transaction_start,
            "the history ends where the copy transaction began"
        );
        assert!(crossed
            .engine
            .event_history
            .range_v2(from..transaction_start)
            .iter()
            .eq(fitted
                .engine
                .event_history
                .range_v2(from..transaction_start)
                .iter()));
        assert!(
            late_charges.is_empty(),
            "charges after the crossing: {late_charges:?}"
        );
        assert!(
            late_writes.is_empty(),
            "writes after the crossing: {late_writes:?}"
        );
        assert!(
            late_reads.is_empty(),
            "size-dependent reads after the crossing: {late_reads:?}"
        );
    }
    fitted
}

/// Answers the driver's decisions until `stop` holds for one: priority is
/// passed, the first offered target is chosen, and retargets are declined.
/// The answer [`drive_to`] gives a decision on its way.
fn drive_answer(decision: &Decision) -> Action {
    match decision {
        Decision::CastSpellOrPass { .. } => Action::Pass,
        Decision::ChooseTargets { legal_targets, .. } => Action::ChooseTarget(legal_targets[0]),
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.iter().copied().take(*count as usize).collect())
        }
        Decision::ChooseSpellCopyRetarget { .. } => Action::ChooseSpellCopyRetarget(false),
        Decision::ChooseEffectTargets { legal_targets, .. } if !legal_targets.is_empty() => {
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        other => panic!("unexpected decision on the way: {other:?}"),
    }
}

fn drive_to(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..32 {
        let decision = advance_until_decision(state);
        if stop(state, &decision) {
            return decision;
        }
        step(state, drive_answer(&decision)).unwrap();
    }
    panic!("the stop decision never came");
}

/// Two spells cast this turn, then the Storm spell `storm` with `target`:
/// the world at P1's priority over the Storm trigger. A sorcery-speed Storm
/// spell (`resolve_first`) follows two Dark Rituals that resolve first; an
/// instant follows Brainstorm and Consider still on the stack.
fn storm_world(storm: &str, target: Option<Target>, resolve_first: bool) -> (GameState, ObjectId) {
    storm_world_from(world(), storm, target, resolve_first)
}

/// [`storm_world`] from `state` (round 8: with a creature to target).
fn storm_world_from(
    mut state: GameState,
    storm: &str,
    target: Option<Target>,
    resolve_first: bool,
) -> (GameState, ObjectId) {
    let (a, b) = if resolve_first {
        ("Dark Ritual", "Dark Ritual")
    } else {
        ("Brainstorm", "Consider")
    };
    let first = put(&mut state, P0, a, Zone::Hand);
    let second = put(&mut state, P0, b, Zone::Hand);
    let spell = put(&mut state, P0, storm, Zone::Hand);
    for _ in 0..8 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::U.pool_index()] = 2;
    pool[ManaColor::B.pool_index()] = 2;
    pool[ManaColor::G.pool_index()] = 2;
    pool[ManaColor::C.pool_index()] = 4;
    for card in [first, second, spell] {
        issue_and_step_for_test(&mut state, Action::CastSpell(card)).unwrap();
        if resolve_first && card != spell {
            drive_to(&mut state, |s, d| {
                matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P0)
                    && s.stack.is_empty()
            });
        }
        if card == spell {
            if let Some(target) = target {
                drive_to(&mut state, |_, d| {
                    matches!(d, Decision::ChooseTargets { .. })
                });
                issue_and_step_for_test(&mut state, Action::ChooseTarget(target)).unwrap();
            }
        }
    }
    // The Storm trigger goes on the stack above the spell; P0 passes and
    // P1 holds priority over it.
    drive_to(&mut state, |s, d| {
        matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P0)
            && s.stack
                .last()
                .is_some_and(|top| top.kind == StackItemKind::TriggeredAbility)
    });
    step(&mut state, Action::Pass).unwrap();
    drive_to(
        &mut state,
        |_, d| matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P1),
    );
    (state, spell)
}

#[test]
fn untargeted_storm_copies_carry_the_crossing_of_either_copy() {
    let (state, weather) = storm_world("Weather the Storm", None, false);
    let fitted = assert_copy_records_carried(&state, Action::Pass, 2, weather);
    assert_eq!(copies_on_stack(&fitted), 2);
}

#[test]
fn tendrils_storm_copies_carry_the_crossing_of_either_copy() {
    let (state, tendrils) = storm_world(
        crate::eternal_cards_v1::e3::TENDRILS_OF_AGONY,
        Some(Target::Player(P1)),
        true,
    );
    let fitted = assert_copy_records_carried(&state, Action::Pass, 2, tendrils);
    assert_eq!(copy_records(&fitted, state.engine.event_history.len()), 2);
}

#[test]
fn chain_of_smog_copy_carries_its_creation_crossing() {
    let mut state = world();
    let chain = put(&mut state, P0, "Chain of Smog", Zone::Hand);
    for _ in 0..3 {
        put(&mut state, P1, "Island", Zone::Hand);
        put(&mut state, P0, "Island", Zone::Library);
    }
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::B.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(chain)).unwrap();
    drive_to(&mut state, |_, d| {
        matches!(d, Decision::ChooseTargets { .. })
    });
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    // P1 discards two (a card selection), then may copy the spell for a
    // new target player (a player selection).
    let offer = drive_to(&mut state, |_, d| {
        matches!(d, Decision::ChooseEffectTargets { player, legal_targets, .. }
            if *player == P1 && legal_targets.contains(&Target::Player(P0)))
    });
    assert!(
        matches!(&offer, Decision::ChooseEffectTargets { legal_targets, .. }
        if legal_targets.contains(&Target::Player(P0)))
    );
    let fitted = assert_copy_records_carried(
        &state,
        Action::ChooseEffectTarget(Target::Player(P0)),
        1,
        chain,
    );
    assert_eq!(copies_on_stack(&fitted), copies_on_stack(&state) + 1);
}

/// Round 23 (audit finding 15): a resumed spell copy whose departure (it
/// ceases to exist) is the crossing settles as the bound halt at the copy's
/// source. Round 22 wrote an invalid-continuation halt after the crossing
/// (the late write "spell departure invalid-continuation halt"). P0 holds
/// three cards, so the copy targeting P0 suspends for P0's discard and
/// resumes; the sweep crosses at every charge of the copy's resolution
/// intervals, its departure included.
#[test]
fn a_resumed_chain_copy_departure_crossing_settles_as_the_bound_halt() {
    let mut state = world();
    let chain = put(&mut state, P0, "Chain of Smog", Zone::Hand);
    for _ in 0..3 {
        put(&mut state, P1, "Island", Zone::Hand);
        put(&mut state, P0, "Island", Zone::Hand);
        put(&mut state, P0, "Island", Zone::Library);
    }
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::B.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(chain)).unwrap();
    drive_to(&mut state, |_, d| {
        matches!(d, Decision::ChooseTargets { .. })
    });
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    drive_to(&mut state, |_, d| {
        matches!(d, Decision::ChooseEffectTargets { player, legal_targets, .. }
            if *player == P1 && legal_targets.contains(&Target::Player(P0)))
    });
    // P1 copies the spell for P0. At the next decision the copy is on the
    // stack.
    step(&mut state, Action::ChooseEffectTarget(Target::Player(P0))).unwrap();
    let _ = advance_until_decision(&mut state);
    assert_eq!(copies_on_stack(&state), 1, "the copy is on the stack");
    let copy = state
        .stack
        .iter()
        .find(|item| item.is_copy)
        .map(|item| item.source)
        .expect("the copy's stack item");
    let origin = state.clone();
    let (swept, late, crossings) =
        crate::step_bound_v1::sweep_v1::sweep_scripted_crossings(state, &[], 6, 7);
    assert!(swept > 0, "the copy's intervals were swept");
    assert!(late.is_empty(), "work after a crossing: {late:?}");
    let unbounded: Vec<_> = crossings
        .iter()
        .filter(|crossing| crossing.source.is_none())
        .map(|crossing| (crossing.interval, crossing.charge, crossing.site.clone()))
        .collect();
    assert!(
        unbounded.is_empty(),
        "crossings without the bound halt: {unbounded:?}"
    );

    // Round 24 (the round-23 review's advisory): the exact source. The
    // copy's departure record commits, then its own charge crosses; that
    // crossing's bound halt names the copy itself. The answer whose interval
    // departs the copy is found without a bound, then each charge of that
    // interval is made the crossing in turn: the first branch holding the
    // departure record is the record's own crossing.
    let departed = |world: &GameState, from: usize| {
        let history = &world.engine.event_history;
        history.range_v2(from..history.len()).iter().any(|event| {
            matches!(event, CommittedEvent::SpellCopyCeasedV1 { copy: ceased, .. }
                if *ceased == copy)
        })
    };
    let mut world = origin;
    let mut decision = advance_until_decision(&mut world);
    let mut departure_interval = None;
    for _ in 0..16 {
        let answer = drive_answer(&decision);
        let before = world.clone();
        let from = world.engine.event_history.len();
        take_driver_counts_v1();
        step(&mut world, answer.clone()).unwrap();
        decision = advance_until_decision(&mut world);
        let cost = take_driver_counts_v1().into_iter().sum::<u64>();
        if departed(&world, from) {
            departure_interval = Some((before, answer, cost));
            break;
        }
    }
    let (before, answer, cost) = departure_interval.expect("the copy departs");
    let from = before.engine.event_history.len();
    let departure = (1..=cost).find_map(|k| {
        let mut branch = before.clone();
        let terminal = crate::step_bound_v1::with_bound_v1(k - 1, || {
            let _ = step(&mut branch, answer.clone());
            advance_until_decision(&mut branch)
        });
        departed(&branch, from).then_some((k, branch, terminal))
    });
    let (charge, branch, terminal) = departure.expect("a charge of the interval departs the copy");
    let history = &branch.engine.event_history;
    assert!(
        matches!(
            history.range_v2(history.len() - 1..history.len()).iter().next(),
            Some(CommittedEvent::SpellCopyCeasedV1 { copy: ceased, .. }) if *ceased == copy
        ),
        "the departure record is the crossing's (charge {charge}), with nothing after it"
    );
    assert_eq!(
        terminal,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: copy,
        },
        "the departure crossing (charge {charge} of {cost}) names the copy"
    );
}

#[test]
fn lutri_copy_carries_its_creation_crossing() {
    let mut state = world();
    let walk = put(&mut state, P0, "Time Walk", Zone::Hand);
    let lutri = put(&mut state, P0, "Lutri, the Spellchaser", Zone::Hand);
    for _ in 0..4 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::U.pool_index()] = 3;
    pool[ManaColor::R.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 3;
    issue_and_step_for_test(&mut state, Action::CastSpell(walk)).unwrap();
    drive_to(
        &mut state,
        |_, d| matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P0),
    );
    step(&mut state, Action::CastSpell(lutri)).unwrap();
    // Lutri resolves over Time Walk; its cast trigger targets Time Walk.
    drive_to(&mut state, |_, d| {
        matches!(d, Decision::ChooseTargets { .. })
    });
    step(&mut state, Action::ChooseTarget(Target::Object(walk))).unwrap();
    drive_to(&mut state, |s, d| {
        matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P0)
            && s.stack.last().is_some_and(|top| top.source == lutri)
    });
    step(&mut state, Action::Pass).unwrap();
    drive_to(
        &mut state,
        |_, d| matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P1),
    );
    let fitted = assert_copy_records_carried(&state, Action::Pass, 1, lutri);
    assert_eq!(copies_on_stack(&fitted), 1);
}

/// Audit of PR #1165 at cf001be7a, finding 10 (round 8): a permanent-
/// targeted Storm copy's retarget crosses at its targeting record, and the
/// retarget flow stops there. Grapeshot, cast at P1's Llanowar Elves after
/// two Dark Rituals, makes two copies; P0 keeps the first copy's target. At
/// the exact fit the first copy's targets are finalized; one step less, the
/// answer crosses at that copy's finalization charge: the bound halt names
/// Grapeshot, the run crosses once, no finalization is recorded, and
/// nothing is charged, written or read after the crossing. The second copy
/// is never staged (the test-only read probe in `stage_copy_retargets`).
#[test]
fn a_grapeshot_copys_retarget_crossing_stops_its_flow() {
    let mut state = world();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    let (mut state, grapeshot) = storm_world_from(
        state,
        crate::eternal_cards_v1::e3::GRAPESHOT,
        Some(Target::Object(elves)),
        true,
    );
    step(&mut state, Action::Pass).unwrap();
    drive_to(&mut state, |_, d| {
        matches!(d, Decision::ChooseEffectTargets { .. })
    });
    let finalized = |state: &GameState| {
        state
            .engine
            .event_history
            .of_kinds_v2(&[EventKindV1::StormCopyTargetsFinalizedV1])
            .count()
    };
    let before = finalized(&state);
    let answer = Action::FinishEffectSelection;
    let made = |remaining: u64| {
        finalized(&answer_at(&state, STEP_BOUND_V1 - remaining, &answer).0) > before
    };
    assert!(made(256), "the kept target is finalized within 256 steps");
    let fit = (0..=256u64)
        .find(|&remaining| made(remaining))
        .expect("an allowance that finalizes the first copy");
    assert!(
        fit >= 1,
        "the finalization follows the answer's first charge"
    );

    take_driver_counts_v1();
    late_charges_v1::take();
    late_charges_v1::take_crossings();
    late_reads_v1::take();
    late_writes_v1::take();
    let (crossed, stop) = answer_at(&state, STEP_BOUND_V1 - (fit - 1), &answer);
    let crossings = late_charges_v1::take_crossings();
    let late_charges = late_charges_v1::take();
    let late_reads = late_reads_v1::take();
    let late_writes = late_writes_v1::take();
    assert_eq!(
        stop,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: grapeshot,
        }
    );
    assert_eq!(crossings, 1, "the run crosses once, at the finalization");
    assert_eq!(finalized(&crossed), before, "no finalization is recorded");
    assert!(
        late_charges.is_empty(),
        "charges after the crossing: {late_charges:?}"
    );
    assert!(
        late_writes.is_empty(),
        "writes after the crossing: {late_writes:?}"
    );
    assert!(
        late_reads.is_empty(),
        "reads after the crossing: {late_reads:?}"
    );
}

/// Audit of PR #1165 at cf001be7a, finding 9 (round 8), genuine play: a
/// Storm trigger is entitled to the spells cast earlier in its own turn,
/// which restore counts from the turn's `UpkeepBegan`. A Dark Ritual on
/// P0's first turn; each later turn passes its upkeep; on P0's next turn a
/// Dark Ritual and then Weather the Storm: Weather's trigger is entitled to
/// one copy, and once it has resolved the game restores (its placement then
/// checked against the history's count).
#[test]
fn a_storm_entitlement_counts_only_its_own_turns_casts() {
    let mut state = world();
    for _ in 0..4 {
        put(&mut state, P1, "Island", Zone::Library);
    }
    let first = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    let second = put(&mut state, P0, "Dark Ritual", Zone::Hand);
    let weather = put(&mut state, P0, "Weather the Storm", Zone::Hand);
    for _ in 0..8 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(first)).unwrap();
    let upkeeps = |state: &GameState| {
        state
            .engine
            .event_history
            .of_kinds_v2(&[EventKindV1::UpkeepBegan])
            .count()
    };
    let start = upkeeps(&state);
    let mut reached = false;
    for _ in 0..300 {
        let decision = advance_until_decision(&mut state);
        if upkeeps(&state) == start + 2
            && state.active_player == P0
            && state.step == Step::Main1
            && state.stack.is_empty()
            && matches!(decision, Decision::CastSpellOrPass { player, .. } if player == P0)
        {
            reached = true;
            break;
        }
        let answer = match decision {
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            other => drive_answer(&other),
        };
        step(&mut state, answer).unwrap();
    }
    assert!(reached, "P0's main phase two turns later");
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::B.pool_index()] = 1;
    pool[ManaColor::G.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(second)).unwrap();
    drive_to(&mut state, |s, d| {
        matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P0) && s.stack.is_empty()
    });
    issue_and_step_for_test(&mut state, Action::CastSpell(weather)).unwrap();
    drive_to(&mut state, |s, d| {
        matches!(d, Decision::CastSpellOrPass { player, .. } if *player == P0) && s.stack.is_empty()
    });
    let entitled: Vec<u16> = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::StormTriggerPlacedV1])
        .filter_map(|(_, event)| match event {
            CommittedEvent::StormTriggerPlacedV1 { entitled, .. } => Some(*entitled),
            _ => None,
        })
        .collect();
    assert_eq!(entitled, [1], "one earlier cast this turn");
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    validate_storm_cast_receipts_v1(&restored).unwrap();
}

/// CI at 3dc68f1b4 (round 9): a Storm copy may target its own producer, and
/// checking it must not check it again without end. Flusterstorm, cast at
/// Brainstorm after Brainstorm and Consider, makes two copies; P0 gives the
/// first copy the original Flusterstorm as its new target. At the second
/// copy's prompt the game restores, and play goes on past it. (At
/// 3dc68f1b4 the batch check checked the first copy's targets by the full
/// stack check, which checks Flusterstorm, its resolving trigger, and that
/// trigger's batch again: the stack overflowed, as in CI's
/// `playable_snapshot_decks_finish_and_replay_through_public_sessions`.)
#[test]
fn a_flusterstorm_copy_aimed_at_its_own_spell_restores_and_plays_on() {
    let mut state = world();
    let brainstorm = put(&mut state, P0, "Brainstorm", Zone::Hand);
    let consider = put(&mut state, P0, "Consider", Zone::Hand);
    let flusterstorm = put(
        &mut state,
        P0,
        crate::eternal_cards_v1::e3::FLUSTERSTORM,
        Zone::Hand,
    );
    for _ in 0..8 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 3;
    for card in [brainstorm, consider, flusterstorm] {
        issue_and_step_for_test(&mut state, Action::CastSpell(card)).unwrap();
        if card == flusterstorm {
            drive_to(&mut state, |_, d| {
                matches!(d, Decision::ChooseTargets { .. })
            });
            issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(brainstorm)))
                .unwrap();
        }
    }
    // Both players pass over the Storm trigger; it makes the copies and
    // offers the first one new targets.
    let prompt = drive_to(&mut state, |_, d| {
        matches!(d, Decision::ChooseEffectTargets { .. })
    });
    let Decision::ChooseEffectTargets { legal_targets, .. } = prompt else {
        unreachable!();
    };
    assert!(
        legal_targets.contains(&Target::Object(flusterstorm)),
        "the original Flusterstorm is a new target for its copy: {legal_targets:?}"
    );
    step(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(flusterstorm)),
    )
    .unwrap();
    let second = advance_until_decision(&mut state);
    assert!(
        matches!(second, Decision::ChooseEffectTargets { .. }),
        "the second copy's prompt: {second:?}"
    );
    let restored: GameState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    validate_storm_cast_receipts_v1(&restored).unwrap();
    let mut restored = restored;
    validate_restored_cast_receipts_v1(&mut restored).unwrap();
    // The second copy keeps its target and the copies go on to resolve.
    step(&mut state, Action::FinishEffectSelection).unwrap();
    let next = advance_until_decision(&mut state);
    assert!(
        !matches!(next, Decision::Halted { .. }),
        "play goes on: {next:?}"
    );
}
