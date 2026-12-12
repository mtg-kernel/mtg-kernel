//! T17 round 13 (PR #1070): the read-only castability and payment previews
//! inside a driver call carry their charges (STANDARD criterion 5).
//!
//! The quotes behind the priority menu, a CastSpell answer and the cast's
//! announcement, the spell-form, spell-mode and cast-mode menus and their
//! answers, the stage gate on every answer of a pending cast, and the final
//! payment's preparation pay a compound cost on scratch copies. Each test
//! makes every charge of one driver call the crossing in turn. A crossing
//! among a preview's charges leaves the live history as it was, settles at
//! the quoted spell with step 65,537 for the whole call, and ends the call:
//! the next driver call returns the bound halt, no partial menu is issued,
//! and nothing is charged or written after it. The previews' counts are
//! pinned exactly against direct metered calls of the same work, so a
//! preview that charged nothing (a detached meter) fails the count.

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1,
    PreviewMeterV1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const BOUND_HALT: UnsupportedMechanic = UnsupportedMechanic::StepBoundExceeded;

/// Main phase, P0 with priority and Wrenn and Six's emblem (retrace for
/// P0's instants and sorceries in the graveyard).
fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    crate::eternal_vintage_e7b_v1::e7b_state(&mut state).wrenn_emblems[0] = 1;
    state
}

/// The steps `work` charges on a carried meter from zero: a direct metered
/// call of one preview, on a copy of `state`.
fn preview_steps(state: &GameState, work: impl FnOnce(&GameState, &PreviewMeterV1)) -> u64 {
    let mut copy = state.clone();
    start_at(&mut copy, 0);
    let meter = PreviewMeterV1::carried(&copy);
    work(&copy, &meter);
    assert!(!meter.crossed());
    meter.carry_to(&mut copy);
    steps_since_decision_v1(&copy)
}

/// One crossing of a call: the charge (from 1) that was step 65,537, the
/// source the halt names, whether the live history grew before it, and the
/// world after the call.
struct Crossing<T> {
    charge: u64,
    source: ObjectId,
    appended: bool,
    result: T,
    world: GameState,
}

/// Runs `run` once from zero to count its charges, then at an exact fit
/// (its last charge is step 65,536: the call completes as the pilot did,
/// with no halt), then makes each charge the crossing in turn. At every
/// crossing the step count is 65,537, nothing is charged or written after
/// it, and the next driver call returns the bound halt without appending.
fn crossings<T: std::fmt::Debug + PartialEq>(
    state: &GameState,
    run: impl Fn(&mut GameState) -> T,
) -> (u64, Vec<Crossing<T>>) {
    let history = state.engine.event_history.len();
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let piloted = run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=4096).contains(&cost), "fixture cost {cost}");
    assert_eq!(pilot.engine.halted, None, "{piloted:?}");
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    late_writes_v1::take();
    let fitted = run(&mut fit);
    assert!(late_writes_v1::take().is_empty());
    assert_eq!(fitted, piloted, "the exact fit completes as the pilot did");
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert!(crate::step_bound_v1::crossed_v1(&fit).is_ok());
    let mut out = Vec::new();
    for charge in 1..=cost {
        let mut crossed = state.clone();
        start_at(&mut crossed, STEP_BOUND_V1 + 1 - charge);
        late_charges_v1::take();
        late_writes_v1::take();
        let result = run(&mut crossed);
        let late_charges = late_charges_v1::take();
        let late_writes = late_writes_v1::take();
        assert!(late_charges.is_empty(), "charge {charge}: {late_charges:?}");
        assert!(late_writes.is_empty(), "charge {charge}: {late_writes:?}");
        assert_eq!(
            steps_since_decision_v1(&crossed),
            STEP_BOUND_V1 + 1,
            "charge {charge}: {result:?}"
        );
        let appended = crossed.engine.event_history.len() > history;
        let events = crossed.engine.event_history.len();
        let Decision::Halted {
            mechanic: BOUND_HALT,
            source,
        } = advance_until_decision(&mut crossed)
        else {
            panic!("charge {charge}: no bound halt after {result:?}");
        };
        assert_eq!(crossed.engine.event_history.len(), events);
        assert_eq!(crossed.engine.halted, Some((BOUND_HALT, source)));
        out.push(Crossing {
            charge,
            source,
            appended,
            result,
            world: crossed,
        });
    }
    (cost, out)
}

/// The preview crossings (the live history unchanged), in charge order.
fn previews<T>(all: &[Crossing<T>]) -> Vec<&Crossing<T>> {
    all.iter().filter(|crossing| !crossing.appended).collect()
}

/// Two retrace compounds in P0's graveyard, in this order: Fireblast (two
/// Mountains for its alternative cost) and Gush (two Islands), with a land
/// in hand for retrace and no mana.
struct Graveyard {
    state: GameState,
    fireblast: ObjectId,
    gush: ObjectId,
}

fn graveyard() -> Graveyard {
    let mut state = world();
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Battlefield);
    put(&mut state, P0, "Island", Zone::Battlefield);
    put(&mut state, P0, "Forest", Zone::Hand);
    let fireblast = put(&mut state, P0, "Fireblast", Zone::Graveyard);
    let gush = put(&mut state, P0, "Gush", Zone::Graveyard);
    assert_eq!(state.players[0].graveyard, vec![fireblast, gush]);
    Graveyard {
        state,
        fireblast,
        gush,
    }
}

/// Checks the preview crossings of a menu walk: a run of crossings naming
/// `first`, then a run naming `second`, `total` in all.
fn walk_order(sources: &[ObjectId], first: ObjectId, second: ObjectId, total: u64) {
    assert_eq!(sources.len() as u64, total, "{sources:?}");
    let split = sources.iter().position(|source| *source != first);
    let split = split.expect("the walk reached the second card");
    assert!(
        split >= 1,
        "the first card's previews come first: {sources:?}"
    );
    assert!(
        sources[split..].iter().all(|source| *source == second),
        "the walk's order: {sources:?}"
    );
}

// ---------------------------------------------------------------------------
// C1: the driver's priority menu.
// ---------------------------------------------------------------------------

#[test]
fn priority_menu_castability_previews_carry_and_stop_at_the_quoted_card() {
    let Graveyard {
        state,
        fireblast,
        gush,
    } = graveyard();
    let menu = preview_steps(&state, |state, meter| {
        assert_eq!(
            castable_spells_metered(P0, state, meter),
            Ok(vec![fireblast, gush])
        );
    });
    let (cost, all) = crossings(&state, advance_until_decision_in_driver_v1);
    let mut previews = previews(&all);
    // Every charge of the menu's quotes is one of this call's.
    let named: Vec<_> = all
        .iter()
        .filter(|crossing| [fireblast, gush].contains(&crossing.source))
        .map(|crossing| crossing.source)
        .collect();
    walk_order(&named, fireblast, gush, menu);
    assert!(cost > menu, "the advance passes charge too");
    previews.retain(|crossing| [fireblast, gush].contains(&crossing.source));
    assert_eq!(previews.len() as u64, menu);
    for crossing in previews {
        // The menu is not issued: the call returns the bound halt.
        assert_eq!(
            crossing.result,
            Decision::Halted {
                mechanic: BOUND_HALT,
                source: crossing.source,
            },
            "charge {}",
            crossing.charge
        );
        assert_eq!(crossing.world.players[0].graveyard, vec![fireblast, gush]);
    }
}

// ---------------------------------------------------------------------------
// C2 and C4: step's CastSpell answer, then the cast's announcement.
// ---------------------------------------------------------------------------

#[test]
fn cast_spell_answer_and_announcement_previews_carry_and_stop_at_the_card() {
    let Graveyard {
        mut state,
        fireblast,
        gush,
    } = graveyard();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let answer = preview_steps(&state, |state, meter| {
        assert_eq!(
            castable_spells_metered(P0, state, meter),
            Ok(vec![fireblast, gush])
        );
    });
    let announcement = preview_steps(&state, |state, meter| {
        assert_eq!(
            granted_graveyard_cast_method_v1(P0, fireblast, state, meter),
            Some(CastMethodV4::Normal)
        );
    });
    let (_, all) = crossings(&state, |s| step(s, Action::CastSpell(fireblast)));
    let previews = previews(&all);
    let sources: Vec<_> = previews.iter().map(|crossing| crossing.source).collect();
    assert_eq!(
        sources.len() as u64,
        answer + announcement,
        "the answer's menu and the announcement's method check: {sources:?}"
    );
    let (menu, method) = sources.split_at(answer as usize);
    walk_order(menu, fireblast, gush, answer);
    assert!(
        method.iter().all(|source| *source == fireblast),
        "{method:?}"
    );
    for crossing in &previews {
        // Nothing of the cast happened.
        assert_eq!(crossing.result, Ok(()));
        assert_eq!(crossing.world.engine.pending_cast, None);
        assert_eq!(crossing.world.players[0].graveyard, vec![fireblast, gush]);
        assert!(crossing.world.stack.is_empty());
    }
}

// ---------------------------------------------------------------------------
// C5: the cast-mode menu and its answer; D1 and the live validation: the
// call that finishes the cast.
// ---------------------------------------------------------------------------

/// Casts Fireblast from the graveyard with six red mana and targets P1: the
/// next decision is its cast-mode menu, which offers both costs (the
/// alternative one is the compound with retrace).
fn fireblast_at_cast_mode() -> (GameState, ObjectId) {
    let Graveyard {
        mut state,
        fireblast,
        ..
    } = graveyard();
    state.players[0].mana_pool[crate::mana::ManaColor::R.pool_index()] = 6;
    issue_and_step_for_test(&mut state, Action::CastSpell(fireblast)).unwrap();
    let Decision::ChooseTargets { spell, .. } = advance_until_decision(&mut state) else {
        panic!("Fireblast's target");
    };
    assert_eq!(spell, fireblast);
    step(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    (state, fireblast)
}

fn pending(state: &GameState) -> PendingCast {
    state.engine.pending_cast.clone().expect("a pending cast")
}

#[test]
fn cast_mode_menu_and_answer_previews_carry_and_stop_at_the_spell() {
    let (state, fireblast) = fireblast_at_cast_mode();
    let def = &card_def::CARD_DEFS[state.objects.get(fireblast).card_def as usize];
    let staged = pending(&state);
    let menu = preview_steps(&state, |state, meter| {
        assert_eq!(
            payable_cast_modes(def, &staged, state, meter),
            vec![CastMode::Normal, CastMode::Alternative]
        );
    });
    assert!(
        menu >= 1,
        "the alternative cost's quote previews its payment"
    );
    // The decision builder.
    let (cost, all) = crossings(&state, drain_pending_cast_or_decide);
    assert_eq!(cost, menu, "the drain's only charges are the menu's quotes");
    for crossing in &all {
        assert!(!crossing.appended);
        assert_eq!(crossing.source, fireblast, "charge {}", crossing.charge);
        assert_eq!(
            crossing.result,
            Some(Decision::Halted {
                mechanic: BOUND_HALT,
                source: fireblast,
            })
        );
        assert_eq!(crossing.world.engine.pending_cast, Some(staged.clone()));
    }
}

/// The cast-mode answer is checked against the same menu, quoted again.
#[test]
fn cast_mode_answer_previews_carry_and_stop_at_the_spell() {
    let (mut state, fireblast) = fireblast_at_cast_mode();
    let def = &card_def::CARD_DEFS[state.objects.get(fireblast).card_def as usize];
    let staged = pending(&state);
    let menu = preview_steps(&state, |state, meter| {
        assert_eq!(
            payable_cast_modes(def, &staged, state, meter),
            vec![CastMode::Normal, CastMode::Alternative]
        );
    });
    let Decision::ChooseCastMode { options, .. } = advance_until_decision(&mut state) else {
        panic!("Fireblast's cast-mode menu");
    };
    assert_eq!(options, vec![CastMode::Normal, CastMode::Alternative]);
    let (_, all) = crossings(&state, |s| {
        step(s, Action::ChooseCastMode(CastMode::Alternative))
    });
    let previews = previews(&all);
    // The stage gate's and the answer's own validation preview nothing
    // before the payment order; the answer's menu is the only preview.
    assert_eq!(previews.len() as u64, menu);
    for crossing in &previews {
        assert_eq!(crossing.source, fireblast);
        assert_eq!(crossing.result, Ok(()));
        assert_eq!(crossing.world.engine.pending_cast, Some(staged.clone()));
    }
}

/// Answers Fireblast's cast through its compound payment up to the last
/// cost pick; returns the world before that pick's answer and the pick.
fn fireblast_before_last_pick() -> (GameState, ObjectId, ObjectId) {
    let (mut state, fireblast) = fireblast_at_cast_mode();
    for _ in 0..8 {
        let decision = advance_until_decision(&mut state);
        match decision {
            Decision::ChooseCastMode { .. } => {
                step(&mut state, Action::ChooseCastMode(CastMode::Alternative)).unwrap();
            }
            Decision::ChooseEffectOption { source, .. } if source == fireblast => {
                step(&mut state, Action::ChooseEffectOption(0)).unwrap();
            }
            Decision::ChooseCostTargets {
                source, candidates, ..
            } if source == fireblast => {
                let cast = pending(&state);
                let costs = compound_cast_cost_v1::Costs::pending(
                    &state,
                    &cast,
                    &card_def::CARD_DEFS[state.objects.get(fireblast).card_def as usize],
                )
                .expect("a compound cost");
                if cast.sacrifice_chosen.len() + 1 == costs.count() {
                    return (state, fireblast, candidates[0]);
                }
                step(&mut state, Action::ChooseCostTarget(candidates[0])).unwrap();
            }
            other => panic!("unexpected decision paying Fireblast: {other:?}"),
        }
    }
    panic!("Fireblast reached no last cost pick");
}

// ---------------------------------------------------------------------------
// A2: the stage gate on an answer while the cast is pending.
// ---------------------------------------------------------------------------

#[test]
fn stage_gate_validation_preview_carries_and_stops_at_the_spell() {
    let (mut state, fireblast, pick) = fireblast_before_last_pick();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseCostTargets { .. }
    ));
    let staged = pending(&state);
    let first = staged.graveyard_cost_first_v1.expect("the order is set");
    let def = &card_def::CARD_DEFS[state.objects.get(fireblast).card_def as usize];
    let costs = compound_cast_cost_v1::Costs::pending(&state, &staged, def).unwrap();
    let validation = preview_steps(&state, |state, meter| {
        assert_eq!(validate_pending_cast_metered(state, &staged, meter), Ok(()));
    });
    let mut picks = staged.sacrifice_chosen.clone();
    picks.push(pick);
    let answer = preview_steps(&state, |state, meter| {
        assert!(costs.can_finish(state, &staged, first, &picks, meter));
    });
    assert!(validation >= 1 && answer >= 1);
    let (_, all) = crossings(&state, |s| step(s, Action::ChooseCostTarget(pick)));
    let previews = previews(&all);
    // The gate's validation, then the answer's own validation and its
    // payment check.
    assert_eq!(previews.len() as u64, validation + validation + answer);
    for crossing in &previews {
        assert_eq!(crossing.source, fireblast);
        assert_eq!(crossing.result, Ok(()));
        assert_eq!(crossing.world.engine.pending_cast, Some(staged.clone()));
    }
}

/// The preview charges of the driver call that finishes a compound cast
/// (its last cost pick answered), from the payment's own pieces rather than
/// through the preparation: the drain's validation and finalize_cast's
/// validation (each one compound quote of the complete payment), then the
/// preparation's quote of the same payment and its projection, where the
/// mana payment and the compound payment are committed on a discarded copy.
pub(super) fn finishing_call_previews(state: &GameState) -> u64 {
    let staged = pending(state);
    let def = &card_def::CARD_DEFS[state.objects.get(staged.spell).card_def as usize];
    let costs =
        compound_cast_cost_v1::Costs::pending(state, &staged, def).expect("a compound cost");
    let first = staged.graveyard_cost_first_v1.expect("the order is set");
    assert_eq!(
        staged.sacrifice_chosen.len(),
        costs.count(),
        "every pick made"
    );
    let quote = preview_steps(state, |state, meter| {
        assert!(costs.can_finish(state, &staged, first, &staged.sacrifice_chosen, meter));
    });
    let method = finalized_cast_method(
        &staged,
        state
            .stack
            .last()
            .and_then(|item| item.v4.cast_method)
            .unwrap(),
        def,
    );
    let selected = spell_costs_v1::selected_spell_mana_costs_for_source_v1(
        staged.spell,
        def,
        (
            method,
            staged.kicked == Some(true),
            staged.mode_chosen.unwrap_or(0),
        ),
        &staged.targets_chosen,
        staged.controller,
        state,
    )
    .expect("the cast's costs");
    let modifiers = spell_cost_generic_modifiers_v1(state, selected.types, staged.controller);
    let (mana, payment) = costs
        .quote(
            &selected,
            state,
            staged.spell,
            staged.controller,
            staged.selected_x_v59().unwrap_or(0),
            modifiers,
            &staged.sacrifice_chosen,
            Some(first),
            &[],
            &PreviewMeterV1::detached(),
        )
        .expect("the complete payment quotes");
    let mut projected = state.clone();
    projected.engine.pending_cast = None;
    projected.engine.pending_discard = None;
    start_at(&mut projected, 0);
    mana.commit(&mut projected, staged.controller, staged.spell);
    payment.commit(&mut projected, staged.controller, staged.spell);
    let commits = steps_since_decision_v1(&projected);
    assert!(quote >= 1 && commits >= 1);
    // Two validations, then the preparation's quote and its commits.
    quote + quote + quote + commits
}

#[test]
fn finishing_call_validations_and_payment_preparation_carry_and_stop_at_the_spell() {
    let (mut state, fireblast, pick) = fireblast_before_last_pick();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseCostTargets { .. }
    ));
    step(&mut state, Action::ChooseCostTarget(pick)).unwrap();
    // The driver call that finishes the cast: the drain's validation, then
    // finalize_cast's own validation and its payment preparation.
    let staged = pending(&state);
    let def = &card_def::CARD_DEFS[state.objects.get(fireblast).card_def as usize];
    let method = finalized_cast_method(
        &staged,
        state
            .stack
            .last()
            .and_then(|item| item.v4.cast_method)
            .unwrap(),
        def,
    );
    let validation = preview_steps(&state, |state, meter| {
        assert_eq!(validate_pending_cast_metered(state, &staged, meter), Ok(()));
    });
    let preparation = preview_steps(&state, |state, meter| {
        assert!(
            spell_costs_v1::prepare_final_spell_payment_v1(state, &staged, method, &[], meter)
                .is_some()
        );
    });
    assert!(validation >= 1, "the live validation previews the payment");
    assert!(preparation >= 1, "the preparation previews the payment");
    let (_, all) = crossings(&state, drain_pending_cast_or_decide);
    let previews = previews(&all);
    let sources: Vec<_> = previews.iter().map(|crossing| crossing.source).collect();
    // The count from the payment's own pieces, independent of the
    // preparation: its quote and its projected commits.
    assert_eq!(
        sources.len() as u64,
        finishing_call_previews(&state),
        "{sources:?}"
    );
    assert_eq!(
        sources.len() as u64,
        validation + validation + preparation,
        "{sources:?}"
    );
    for crossing in &previews {
        assert_eq!(crossing.source, fireblast);
        // The cast is still staged: no payment, no move.
        assert_eq!(crossing.world.engine.pending_cast, Some(staged.clone()));
        assert_eq!(
            crossing.result,
            Some(Decision::Halted {
                mechanic: BOUND_HALT,
                source: fireblast,
            })
        );
    }
}

// ---------------------------------------------------------------------------
// C7 and C8: the spell-form and spell-mode menus, and the mode answer.
// Bone Shards (sacrifice a creature or discard a card, as its two forms)
// from the graveyard with retrace: each form's quote is a compound.
// ---------------------------------------------------------------------------

struct BoneShards {
    state: GameState,
    shards: ObjectId,
}

fn bone_shards_cast() -> BoneShards {
    let mut state = world();
    state.players[0].mana_pool[crate::mana::ManaColor::B.pool_index()] = 1;
    put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    put(&mut state, P1, "Wild Mongrel", Zone::Battlefield);
    put(&mut state, P0, "Forest", Zone::Hand);
    put(&mut state, P0, "Brainstorm", Zone::Hand);
    let shards = put(&mut state, P0, "Bone Shards", Zone::Graveyard);
    issue_and_step_for_test(&mut state, Action::CastSpell(shards)).unwrap();
    BoneShards { state, shards }
}

#[test]
fn spell_form_and_mode_menu_previews_carry_and_stop_at_the_spell() {
    let BoneShards { state, shards } = bone_shards_cast();
    let def = &card_def::CARD_DEFS[state.objects.get(shards).card_def as usize];
    let staged = pending(&state);
    assert_eq!(staged.mode_chosen, None);
    let forms = preview_steps(&state, |state, meter| {
        assert_eq!(
            viable_pending_spell_forms(def, &staged, state, meter),
            vec![0, 1]
        );
    });
    let modes = preview_steps(&state, |state, meter| {
        assert_eq!(
            payable_pending_spell_modes(def, &staged, state, meter),
            vec![0, 1]
        );
    });
    assert!(forms >= 2 && modes >= 2, "each form's quote is a compound");
    let (cost, all) = crossings(&state, drain_pending_cast_or_decide);
    // The targeting gate's form check, then the mode menu.
    assert_eq!(cost, forms + modes);
    for crossing in &all {
        assert!(!crossing.appended);
        assert_eq!(crossing.source, shards, "charge {}", crossing.charge);
        assert_eq!(
            crossing.result,
            Some(Decision::Halted {
                mechanic: BOUND_HALT,
                source: shards,
            })
        );
        assert_eq!(crossing.world.engine.pending_cast, Some(staged.clone()));
    }
}

#[test]
fn spell_mode_answer_previews_carry_and_stop_at_the_spell() {
    let BoneShards { mut state, shards } = bone_shards_cast();
    let def = &card_def::CARD_DEFS[state.objects.get(shards).card_def as usize];
    let Decision::ChooseSpellMode { legal_modes, .. } = advance_until_decision(&mut state) else {
        panic!("Bone Shards' form menu");
    };
    assert_eq!(legal_modes, vec![0, 1]);
    let staged = pending(&state);
    let modes = preview_steps(&state, |state, meter| {
        assert_eq!(
            payable_pending_spell_modes(def, &staged, state, meter),
            vec![0, 1]
        );
    });
    let (_, all) = crossings(&state, |s| step(s, Action::ChooseSpellMode(1)));
    let previews = previews(&all);
    assert_eq!(previews.len() as u64, modes);
    for crossing in &previews {
        assert_eq!(crossing.source, shards);
        assert_eq!(crossing.result, Ok(()));
        assert_eq!(crossing.world.engine.pending_cast, Some(staged.clone()));
    }
}

// ---------------------------------------------------------------------------
// The route roster at the announcement: Fireblast with retrace and
// Snapcaster Mage's flashback grant has two graveyard routes, and the
// announcement quotes each before it records the offer.
// ---------------------------------------------------------------------------

#[test]
fn announcement_route_roster_previews_carry_and_stop_at_the_card() {
    let mut state = world();
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    put(&mut state, P0, "Mountain", Zone::Battlefield);
    put(&mut state, P0, "Forest", Zone::Hand);
    let fireblast = put(&mut state, P0, "Fireblast", Zone::Graveyard);
    // Snapcaster Mage's grant, as its entry trigger records it (the fixture
    // writes the record; t17_cast_receipts_tests does the same).
    let grant = crate::eternal_lurrus_v1::TurnGrantV1 {
        card: crate::state::ObjectLinkV4 {
            object: fireblast,
            zone_change_count: state.objects.get(fireblast).zone_change_count,
        },
        turn: state.turn_key_v1(),
        active: P0,
    };
    crate::eternal_lurrus_v1::lurrus_state(&mut state)
        .flashback_grants
        .push(grant);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let menu = preview_steps(&state, |state, meter| {
        assert_eq!(
            castable_spells_metered(P0, state, meter),
            Ok(vec![fireblast])
        );
    });
    let roster = preview_steps(&state, |state, meter| {
        assert_eq!(
            sphinx_lore_cast_v1::routes(state, fireblast, P0, meter),
            vec![sphinx_lore_cast_v1::RouteV1::Retrace]
        );
    });
    assert!(
        roster >= 1,
        "the retrace route's quote previews its payment"
    );
    let (_, all) = crossings(&state, |s| step(s, Action::CastSpell(fireblast)));
    // Before the announcement records its offer, the answer's menu and the
    // roster are the only charges.
    let previews = previews(&all);
    assert_eq!(previews.len() as u64, menu + roster);
    for crossing in &previews {
        assert_eq!(crossing.source, fireblast, "charge {}", crossing.charge);
        assert_eq!(crossing.result, Ok(()));
        assert_eq!(crossing.world.engine.pending_cast, None);
        assert_eq!(crossing.world.objects.get(fireblast).zone, Zone::Graveyard);
    }
}

// ---------------------------------------------------------------------------
// D2: the FinishCast discard's payment preparation projects the discard on a
// discarded copy. Bone Shards cast from hand, paying its discard form.
// ---------------------------------------------------------------------------

#[test]
fn finish_cast_discard_projection_carries_and_stops_at_the_spell() {
    let mut state = world();
    let swamp = put(&mut state, P0, "Swamp", Zone::Battlefield);
    let target = put(&mut state, P1, "Wild Mongrel", Zone::Battlefield);
    let discarded = put(&mut state, P0, "Brainstorm", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    let shards = put(&mut state, P0, "Bone Shards", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::CastSpell(shards)).unwrap();
    let mut offered = false;
    for _ in 0..8 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseSpellMode { legal_modes, .. } => {
                assert!(legal_modes.contains(&0), "the discard form");
                Action::ChooseSpellMode(0)
            }
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target)),
            Decision::Discard {
                player, choices, ..
            } => {
                assert_eq!(player, P0);
                assert!(choices.contains(&discarded));
                offered = true;
                break;
            }
            other => panic!("unexpected decision casting Bone Shards: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    assert!(offered, "the discard form's cost is a FinishCast discard");
    let staged = pending(&state);
    // The projected actions are the chosen discard and one Swamp payment.
    // Count their direct commits on a copy, independently of preparation.
    let mut projected = state.clone();
    projected.engine.pending_cast = None;
    projected.engine.pending_discard = None;
    start_at(&mut projected, 0);
    commit_discarded_card(&mut projected, discarded);
    assert_eq!(projected.objects.get(discarded).zone, Zone::Graveyard);
    let discard_steps = steps_since_decision_v1(&projected);
    let plan = mana::PaymentPlan {
        taps: vec![(swamp, crate::mana::ManaColor::B)],
        ..Default::default()
    };
    assert_eq!(pay_plan(&mut projected, P0, &plan), 1);
    let projection = steps_since_decision_v1(&projected);
    assert!(discard_steps > 0);
    assert_eq!(projection - discard_steps, 2, "one Tap and one ManaAdded");

    let (_, all) = crossings(&state, |s| {
        let result = step(s, Action::Discard(vec![discarded]));
        if s.engine.halted.is_none() {
            assert!(s.engine.pending_cast.is_none());
            assert!(s.engine.pending_discard.is_none());
            assert_eq!(s.stack.last().map(|item| item.source), Some(shards));
            assert!(s.objects.get(swamp).tapped);
        }
        result
    });
    let previews = previews(&all);
    assert_eq!(previews.len() as u64, projection);
    for crossing in &previews {
        assert_eq!(crossing.source, shards, "charge {}", crossing.charge);
        assert_eq!(crossing.result, Ok(()));
        // Nothing was paid: the card is still in hand and the cast staged.
        assert_eq!(
            crossing.world.engine.event_history,
            state.engine.event_history
        );
        assert_eq!(crossing.world.objects.get(discarded).zone, Zone::Hand);
        assert!(!crossing.world.objects.get(swamp).tapped);
        assert_eq!(crossing.world.engine.pending_cast, Some(staged.clone()));
        assert!(crossing.world.engine.pending_discard.is_some());
    }
}

// A crossing can end the scratch payment before the caller tries a second
// target or method. Check attempts as well as actual charges, since the
// quote routine itself refuses an already crossed meter.
fn check_target_walk(state: &GameState, walk: impl Fn(&GameState, &PreviewMeterV1) -> bool) {
    let cost = preview_steps(state, |s, meter| assert!(walk(s, meter)));
    assert!(
        (1..=4096).contains(&cost),
        "expected a compound payment, got {cost} steps"
    );
    for remaining in 0..=cost {
        let mut live = state.clone();
        start_at(&mut live, STEP_BOUND_V1 - remaining);
        let meter = PreviewMeterV1::carried(&live);
        let fits = remaining == cost;
        late_charges_v1::take();
        late_writes_v1::take();
        assert_eq!(walk(&live, &meter), fits);
        assert_eq!(meter.crossed(), !fits);
        let charges = late_charges_v1::take();
        let attempts = late_writes_v1::take();
        assert!(charges.is_empty(), "{remaining} steps left: {charges:?}");
        assert!(attempts.is_empty(), "{remaining} steps left: {attempts:?}");
        assert_eq!(meter.carry_to(&mut live), !fits);
        assert_eq!(
            steps_since_decision_v1(&live),
            STEP_BOUND_V1 + u64::from(!fits)
        );
        assert_eq!(
            live.engine.event_history.len(),
            state.engine.event_history.len()
        );
    }
}

#[test]
fn quoted_target_walk_stops_before_another_torch_or_payment_method() {
    use crate::mana::ManaColor;
    let mut state = world();
    state.active_player = P1;
    state.priority_player = P1;
    let torch = put(&mut state, P1, "Kaervek's Torch", Zone::Hand);
    state.players[P1.index()].mana_pool[ManaColor::R.pool_index()] = 2;
    let deprive = put(&mut state, P0, "Deprive", Zone::Graveyard);
    put(&mut state, P0, "Island", Zone::Battlefield);
    put(&mut state, P0, "Forest", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 4;
    issue_and_step_for_test(&mut state, Action::CastSpell(torch)).unwrap();
    for _ in 0..2 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P0)),
            other => panic!("unexpected Torch announcement: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    let (copy, _) = copy_spell_for(&mut state, torch, P1).unwrap();
    let def = &card_def::CARD_DEFS[state.objects.get(deprive).card_def as usize];
    let targets = completable_next_targets_for_controller_and_source(
        def.target_spec,
        &[],
        P0,
        targeting_source_for_object(&state, deprive),
        &state,
    );
    assert_eq!(targets.len(), 2);
    for spell in [torch, copy] {
        assert!(targets.contains(&Target::Object(spell)));
    }
    // Retrace requires a land discard as well as Deprive's printed bounce.
    check_target_walk(&state, |s, meter| {
        torch_mode_payable_v1(
            def,
            deprive,
            Zone::Graveyard,
            CastMethodV4::Normal,
            0,
            P0,
            s,
            None,
            meter,
        )
    });
}

#[test]
fn quoted_target_walk_stops_before_extending_a_sibling_prefix() {
    let mut state = world();
    let spell = put(&mut state, P0, "Ride's End", Zone::Graveyard);
    put(&mut state, P0, "Forest", Zone::Hand);
    put(&mut state, P0, "Brainstorm", Zone::Hand);
    state.players[P0.index()].mana_pool[crate::mana::ManaColor::W.pool_index()] = 2;
    for _ in 0..2 {
        let creature = put(&mut state, P1, "Thraben Inspector", Zone::Battlefield);
        state.objects.get_mut(creature).tapped = true;
    }
    // No printed reducer carries a second object cost. Compose one just
    // for this walk. The empty prefix is too expensive, but either tapped
    // target makes a discard plus retrace payment affordable.
    let def = card_def::CardDef {
        additional_cost: Some(&[card_def::CostComponent::DiscardCards(1)]),
        flashback: None,
        escape: None,
        mode2: None,
        mode3: None,
        omen: None,
        bestow: None,
        adventure: None,
        transform_face: None,
        saga: None,
        ..card_def::CARD_DEFS[state.objects.get(spell).card_def as usize]
    };
    assert_eq!(
        completable_next_targets_for_controller_and_source(
            def.target_spec,
            &[],
            P0,
            targeting_source_for_object(&state, spell),
            &state,
        )
        .len(),
        2
    );
    check_target_walk(&state, |s, meter| {
        cast_target_prefix_is_payable(
            &def,
            spell,
            def.target_spec,
            P0,
            &[],
            s,
            (CastMethodV4::Normal, None),
            meter,
        )
    });
}

#[test]
fn deprive_detached_payment_stops_before_the_land_scan_and_retry() {
    use crate::mana::ManaColor;
    use crate::step_bound_v1::{late_reads_v1, with_bound_v1};

    let mut state = world();
    state.active_player = P1;
    state.priority_player = P1;
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let spell = put(&mut state, P0, "Deprive", Zone::Hand);
    let lands = [0, 1].map(|_| put(&mut state, P0, "Island", Zone::Battlefield));
    state.players[P1.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P0))).unwrap();
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    assert_eq!(state.stack.last().unwrap().source, bolt);

    let def = &card_def::CARD_DEFS[state.objects.get(spell).card_def as usize];
    let selected = spell_costs_v1::selected_spell_mana_costs_for_source_v1(
        spell,
        def,
        (CastMethodV4::Normal, false, 0),
        &[Target::Object(bolt)],
        P0,
        &state,
    )
    .unwrap();
    let choices = selected
        .component_choices_v1(def, CastMethodV4::Normal, P0, &state, &[lands[0]])
        .unwrap();
    let groups = choices
        .chosen_by_group
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    let quote = |s: &GameState| {
        selected.payment_plan_with_component_choices_v1(0, P0, spell, s, (0, 0), &groups, &[])
    };

    // The detached check starts at zero even with no live steps left.
    start_at(&mut state, STEP_BOUND_V1);
    let original = state.diagnostic_state_hash();
    let plan = quote(&state).expect("a tapped Island can still be returned");
    assert_eq!(plan.mana.taps.len(), 2);
    assert_eq!(steps_since_decision_v1(&state), STEP_BOUND_V1);
    assert_eq!(state.diagnostic_state_hash(), original);
    let mut scratch = state.clone();
    let spent = PreviewMeterV1::detached().run(&mut scratch, |s| plan.commit(s, P0, spell));
    assert_eq!(spent, 2);
    let cost = steps_since_decision_v1(&scratch);
    assert!((1..=64).contains(&cost));
    assert!(lands.iter().all(|&id| scratch.objects.get(id).tapped));

    start_at(&mut state, 0);
    let unspent = state.diagnostic_state_hash();
    assert!(with_bound_v1(cost, || quote(&state)).is_some());
    for limit in 0..cost {
        late_reads_v1::take();
        late_charges_v1::take();
        assert!(
            with_bound_v1(limit, || quote(&state)).is_none(),
            "limit {limit}"
        );
        assert!(late_reads_v1::take().is_empty());
        assert!(late_charges_v1::take().is_empty());
        assert_eq!(steps_since_decision_v1(&state), 0);
    }
    assert_eq!(state.diagnostic_state_hash(), unspent);
    assert!(lands.iter().all(|&id| !state.objects.get(id).tapped));
}
