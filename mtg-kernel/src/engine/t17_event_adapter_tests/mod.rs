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

/// The stack item of `source`'s resolving spell or ability of `kind`, with
/// `targets`. A nonspell item is the production trigger candidate
/// (`pending_trigger_stack_candidate`) of a source-bound trigger, with the
/// ability's kind. A spell item carries no ability source contract and no
/// inline program, as a cast spell does. Targets and their contracts are
/// item fields.
fn resolving_item(
    state: &GameState,
    source: ObjectId,
    kind: StackItemKind,
    targets: &[Target],
) -> StackItem {
    assert_ne!(source, ObjectId(0));
    let contract = AbilitySourceContractV4::capture(state, source);
    let trigger =
        crate::eternal_cards_v1::delayed_trigger(contract, P0, EffectOp::Sequence(vec![]));
    let mut item = pending_trigger_stack_candidate(state, &trigger).unwrap();
    item.kind = kind;
    if kind == StackItemKind::Spell {
        item.inline_effect = None;
        item.v4.ability_source_contract = None;
    }
    item.targets = targets.to_vec();
    item.v4.target_contracts = targets
        .iter()
        .map(|&t| StackTargetContractV4::capture(state, t))
        .collect();
    item
}

/// The context the resolution driver builds for `item`
/// (`resolution_exec_ctx_v1`). Its two driver inputs have their defaults
/// here, as in the driver for these fixtures: no item program has a native
/// damage op (so no Niv-Mizzet damage origin), and every target still has
/// its chosen copiable values (so no copy-legal slot).
fn resolution_context(state: &GameState, item: &StackItem) -> ExecCtx {
    assert!(event::niv_damage_origin_for_saved_item_v1(state, item).is_none());
    let legal = vec![true; item.targets.len()];
    assert!(copy_legal_targets_v1(state, item, &legal).is_empty());
    resolution_exec_ctx_v1(state, item, None, Vec::new())
}

/// The kind of `source`'s resolving item when the fixture names none: a
/// spell for a source in a hand or on the stack, otherwise a triggered
/// ability.
fn default_kind(state: &GameState, source: ObjectId) -> StackItemKind {
    match state.objects.get(source).zone {
        Zone::Hand | Zone::Stack => StackItemKind::Spell,
        _ => StackItemKind::TriggeredAbility,
    }
}

/// The context of `source`'s resolving spell or triggered ability (see
/// `default_kind`), with `targets`.
fn ctx(state: &GameState, source: ObjectId, targets: &[Target]) -> ExecCtx {
    let item = resolving_item(state, source, default_kind(state, source), targets);
    resolution_context(state, &item)
}

/// The context of `source`'s resolving activated ability, with `targets`.
fn activated(state: &GameState, source: ObjectId, targets: &[Target]) -> ExecCtx {
    let item = resolving_item(state, source, StackItemKind::ActivatedAbility, targets);
    resolution_context(state, &item)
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
