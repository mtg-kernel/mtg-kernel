use super::*;
use crate::effect::EffectContinuation;
use crate::eternal_cards_v1::EternalOpV1;
use crate::policy_observation_v6::tests::{put, ready_state};
use crate::standard_cards_v1::{self, StandardOpV1};
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

mod payments;
mod resolution;
mod selections;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = ready_state();
    // Keep the resolving source distinct from the no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn ctx(state: &GameState, source: ObjectId, targets: &[Target]) -> ExecCtx {
    let mut ctx = ExecCtx::no_targets(source, P0);
    ctx.ability_source_contract = Some(AbilitySourceContractV4::capture(state, source));
    ctx.targets = targets.to_vec();
    ctx.target_contracts = targets
        .iter()
        .map(|&t| StackTargetContractV4::capture(state, t))
        .collect();
    ctx
}

fn standard(op: EternalOpV1) -> StandardOpV1 {
    StandardOpV1::EternalV1(op)
}

fn moved(card: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: old, to: new, .. }
        if *object == card && *old == from && *new == to)
    }
}

/// Return the complete exact-fit world and the world stopped on the named receipt.
/// The receipt helper also places that receipt immediately on the uncrossed side.
fn boundary<T>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let mut control = state.clone();
    start_at(&mut control, 0);
    let _ = run(&mut control);
    let cost = steps_since_decision_v1(&control);
    assert!((1..=128).contains(&cost));
    assert_eq!(control.engine.halted, None);

    let mut fits = state.clone();
    start_at(&mut fits, STEP_BOUND_V1 - cost);
    let _ = run(&mut fits);
    assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
    assert_eq!(fits, control);

    let (_, (mut crossed, (late_charges, late_writes))) = around_receipt(
        state,
        |branch| {
            late_charges_v1::take();
            late_writes_v1::take();
            let _ = run(branch);
            (late_charges_v1::take(), late_writes_v1::take())
        },
        receipt,
    );
    assert!(late_charges.is_empty(), "{late_charges:?}");
    assert!(late_writes.is_empty(), "{late_writes:?}");
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert_ne!(source, ObjectId(0));
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    let count = crossed.engine.event_history.len();
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source
        }
    );
    assert_eq!(crossed.engine.event_history.len(), count);
    (fits, crossed)
}
