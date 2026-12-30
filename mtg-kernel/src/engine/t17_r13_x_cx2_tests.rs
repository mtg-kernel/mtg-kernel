use super::*;
use crate::eternal_legacy_e9a_v1::{live_link, TurnV1};
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1, receipt_tests_v1::start_at,
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn cast(
    state: &mut GameState,
    name: &str,
    mana: &[ManaColor],
    mode: Option<u8>,
    targets: &[Target],
) -> ObjectId {
    let spell = put(state, P0, name, Zone::Hand);
    for color in mana {
        state.players[P0.index()].mana_pool[color.pool_index()] += 1;
    }
    issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
    if let Some(mode) = mode {
        issue_and_step_for_test(state, Action::ChooseSpellMode(mode)).unwrap();
    }
    for &target in targets {
        issue_and_step_for_test(state, Action::ChooseTarget(target)).unwrap();
    }
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { .. }
    ));
    let item = state.stack.last().expect("the spell was cast");
    assert_eq!(item.source, spell);
    assert_eq!(item.mode_chosen, mode.unwrap_or(0));
    assert_eq!(item.targets.as_slice(), targets);
    spell
}

/// Resolves a real stack spell with its final charge at step 65,536, then
/// with the selected receipt as step 65,537. Every receipt through that
/// crossing agrees with the pilot and the resolving spell owns the halt.
fn resolve_at_bound(
    origin: &GameState,
    source: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let start = origin.engine.event_history.len();
    let receipts = |state: &GameState, end: usize| {
        state
            .engine
            .event_history
            .range_v2(start..end)
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut pilot = origin.clone();
    start_at(&mut pilot, 0);
    assert_eq!(
        resolve_top_of_stack(&mut pilot),
        ResolutionProgress::Complete
    );
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost), "fixture cost: {cost}");
    let expected = receipts(&pilot, pilot.engine.event_history.len());
    let selected = expected
        .iter()
        .position(&receipt)
        .expect("resolution commits the selected receipt");

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(resolve_top_of_stack(&mut fit), ResolutionProgress::Complete);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.objects.get(source).zone, Zone::Graveyard);
    assert_eq!(receipts(&fit, fit.engine.event_history.len()), expected);

    for remaining in 0..cost {
        let mut crossed = origin.clone();
        start_at(&mut crossed, STEP_BOUND_V1 - remaining);
        late_charges_v1::take();
        late_writes_v1::take();
        let result = resolve_top_of_stack(&mut crossed);
        let charges = late_charges_v1::take();
        let writes = late_writes_v1::take();
        if !crossed
            .engine
            .event_history
            .get(start + selected)
            .is_some_and(&receipt)
        {
            continue;
        }
        assert_eq!(result, ResolutionProgress::Suspended);
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        assert!(charges.is_empty(), "charges after crossing: {charges:?}");
        assert!(writes.is_empty(), "work after crossing: {writes:?}");
        let end = crossed.engine.event_history.len();
        assert_eq!(end, start + selected + 1);
        assert_eq!(receipts(&crossed, end), expected[..=selected]);
        assert_eq!(
            crossed.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, source))
        );
        let mut next = crossed.clone();
        assert_eq!(
            advance_until_decision(&mut next),
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source,
            }
        );
        assert_eq!(next.engine.event_history.len(), end);
        return (fit, crossed);
    }
    panic!("the selected receipt never crossed");
}

fn destroyed(permanent: ObjectId) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(
            event,
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                ..
            } if *object == permanent
        )
    }
}

fn damage(source: ObjectId, target: Target, amount: i32) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        *event
            == CommittedEvent::Damage {
                source,
                target,
                amount,
            }
    }
}

#[test]
fn flame_of_anor_destroy_crossing_skips_creature_revalidation() {
    let mut state = world();
    put(&mut state, P0, "Snapcaster Mage", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let flame = cast(
        &mut state,
        "Flame of Anor",
        &[ManaColor::U, ManaColor::R, ManaColor::C],
        Some(5),
        &[Target::Object(ring), Target::Object(elves)],
    );
    let (fit, crossed) = resolve_at_bound(&state, flame, destroyed(ring));
    assert_eq!(fit.objects.get(ring).zone, Zone::Graveyard);
    assert!(fit
        .engine
        .event_history
        .iter()
        .any(damage(flame, Target::Object(elves), 5)));
    assert_eq!(crossed.objects.get(ring).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(elves).damage, 0);
}

#[test]
fn damn_destroy_crossing_keeps_the_no_regeneration_record() {
    let mut state = world();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let damn = cast(
        &mut state,
        "Damn",
        &[ManaColor::B; 2],
        None,
        &[Target::Object(elves)],
    );
    let record = (live_link(&state, elves), TurnV1::now(&state));
    let (fit, crossed) = resolve_at_bound(&state, damn, destroyed(elves));
    assert_eq!(fit.objects.get(elves).zone, Zone::Graveyard);
    assert!(fit
        .eternal_v1
        .as_ref()
        .unwrap()
        .p1a
        .no_regeneration
        .is_empty());
    assert_eq!(crossed.objects.get(elves).zone, Zone::Graveyard);
    assert_eq!(
        crossed.eternal_v1.as_ref().unwrap().p1a.no_regeneration,
        [record]
    );
}

struct Confluence {
    state: GameState,
    spell: ObjectId,
    creature: ObjectId,
    artifacts: [ObjectId; 2],
}

fn confluence_on_stack(mode: u8) -> Confluence {
    let mut state = world();
    let creature = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let petal = put(&mut state, P1, "Lotus Petal", Zone::Battlefield);
    let spell = cast(
        &mut state,
        "Fiery Confluence",
        &[ManaColor::R, ManaColor::R, ManaColor::C, ManaColor::C],
        Some(mode),
        &[Target::Object(ring), Target::Object(petal)],
    );
    Confluence {
        state,
        spell,
        creature,
        artifacts: [ring, petal],
    }
}

#[test]
fn fiery_confluence_destroy_crossing_skips_the_next_artifact() {
    // Opponent damage, then destroy two artifacts.
    let Confluence {
        state,
        spell,
        artifacts: [ring, petal],
        ..
    } = confluence_on_stack(8);
    let (fit, crossed) = resolve_at_bound(&state, spell, destroyed(ring));
    assert_eq!(fit.objects.get(ring).zone, Zone::Graveyard);
    assert_eq!(fit.objects.get(petal).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(ring).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(petal).zone, Zone::Battlefield);
}

#[test]
fn fiery_confluence_creature_damage_crossing_skips_artifact_revalidation() {
    // Damage each creature, then destroy two artifacts.
    let Confluence {
        state,
        spell,
        creature,
        artifacts,
    } = confluence_on_stack(5);
    let (fit, crossed) =
        resolve_at_bound(&state, spell, damage(spell, Target::Object(creature), 1));
    for artifact in artifacts {
        assert_eq!(fit.objects.get(artifact).zone, Zone::Graveyard);
        assert_eq!(crossed.objects.get(artifact).zone, Zone::Battlefield);
    }
    assert_eq!(crossed.objects.get(creature).damage, 1);
}

#[test]
fn fiery_confluence_opponent_damage_crossing_skips_artifact_revalidation() {
    // Opponent damage, then destroy two artifacts.
    let Confluence {
        state,
        spell,
        artifacts,
        ..
    } = confluence_on_stack(8);
    let (fit, crossed) = resolve_at_bound(&state, spell, damage(spell, Target::Player(P1), 2));
    for artifact in artifacts {
        assert_eq!(fit.objects.get(artifact).zone, Zone::Graveyard);
        assert_eq!(crossed.objects.get(artifact).zone, Zone::Battlefield);
    }
    assert_eq!(
        crossed.players[P1.index()].life,
        state.players[P1.index()].life - 2
    );
}
