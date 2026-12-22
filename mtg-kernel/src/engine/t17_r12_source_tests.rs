//! T17 round 12 (PR #1070): the first crossing names its exact source and
//! nothing follows it. Each test runs the step so that one named receipt is
//! step 65,537 (the first crossing) and checks the halt's source and that
//! the named follow-up did not happen; the same step ending at exactly
//! 65,536 completes normally.
//!
//! Not built here (see the notes file): the death-capture loop (2acc330f4)
//! and the power/toughness preview's attachment stop (7d6dcfd81). Their
//! observers and attachment receipts come only from Limited FDN cards
//! (Spinner of Souls, High-Society Hunter, Vengeful Bloodwitch, Fiendish
//! Panda, Fake Your Own Death, Doubling Season), which the eternal-fixtures
//! registry (Pauper, Standard and Eternal) does not include.

use super::*;
use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::{JournalV1, FIRST_PREPARED_CHARGE};
use crate::policy_observation_v6::tests::{put, ready_state};
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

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

fn moved(card: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: old, to: new, .. }
        if *object == card && *old == from && *new == to)
    }
}

fn halted_at(source: ObjectId) -> Option<(UnsupportedMechanic, ObjectId)> {
    Some((UnsupportedMechanic::StepBoundExceeded, source))
}

/// The run from `origin` whose last charge is exactly step 65,536: it
/// completes with no halt and the same world and history as an unbounded
/// run. Returns that world.
fn exact_fit<T>(origin: &GameState, run: impl Fn(&mut GameState) -> T) -> GameState {
    let mut control = origin.clone();
    start_at(&mut control, 0);
    let _ = run(&mut control);
    let cost = steps_since_decision_v1(&control);
    assert!((1..=128).contains(&cost), "fixture cost: {cost}");
    assert_eq!(control.engine.halted, None);

    let mut fits = origin.clone();
    start_at(&mut fits, STEP_BOUND_V1 - cost);
    let _ = run(&mut fits);
    assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
    assert_eq!(fits.engine.halted, None);
    assert_eq!(fits.engine.event_history, control.engine.event_history);
    assert_eq!(fits.state_hash(), control.state_hash());
    fits
}

/// The exact-fit world and the world whose named receipt is step 65,537.
/// The crossed run does no charge and no tracked write after the crossing,
/// and its halt (also the next decision) names `source`.
fn bounded<T>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let fits = exact_fit(state, &run);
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
    assert_eq!(crossed.engine.halted, halted_at(source));
    let count = crossed.engine.event_history.len();
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
    assert_eq!(crossed.engine.event_history.len(), count);
    (fits, crossed)
}

// ---- 8cb74946b: a running effect names its own source -------------------------

/// The stack's items by source and stack id.
fn stack_ids(state: &GameState) -> Vec<(ObjectId, crate::ids::StackItemId)> {
    state
        .stack
        .iter()
        .map(|item| (item.source, item.v4.stack_item_id))
        .collect()
}

/// Flash resolving over a Brainstorm: Flash puts Phyrexian Metamorph onto
/// the battlefield and the Metamorph copies Mind Stone.
struct FlashOverBrainstorm {
    state: GameState,
    flash: ObjectId,
    metamorph: ObjectId,
    donor: ObjectId,
    underneath: StackItem,
}

impl FlashOverBrainstorm {
    fn new() -> Self {
        let island = card_def::card_id_by_name("Island").unwrap();
        let mut state = GameState::new_from_libraries_environment_v2(
            &[island; 3],
            &[island; 3],
            crate::rl::card_name,
            17,
        );
        state.step = Step::Main1;
        let flash = put(&mut state, P0, "Flash", Zone::Hand);
        let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
        let donor = put(&mut state, P1, "Mind Stone", Zone::Battlefield);
        let brainstorm = put(&mut state, P0, "Brainstorm", Zone::Hand);
        assert!(![flash, metamorph, donor, brainstorm].contains(&ObjectId(0)));

        state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
        begin_cast(&mut state, P0, brainstorm);
        finalize_cast(&mut state, Vec::new()).unwrap();
        let underneath = state.stack.last().unwrap().clone();
        assert_eq!(underneath.source, brainstorm);

        state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        issue_and_step_for_test(&mut state, Action::CastSpell(flash)).unwrap();
        assert_eq!(state.stack.len(), 2);
        assert_eq!(state.stack.last().unwrap().source, flash);

        let mut fixture = Self {
            state,
            flash,
            metamorph,
            donor,
            underneath,
        };
        fixture.reach_donor();
        fixture
    }

    fn reach_donor(&mut self) {
        for _ in 0..24 {
            let action = match advance_until_decision(&mut self.state) {
                Decision::ChooseEffectTargets { source, .. } if source == self.metamorph => {
                    // Flash stays on top while its effect waits for this
                    // choice; the Brainstorm stays below it.
                    let stack = stack_ids(&self.state);
                    assert_eq!(stack.len(), 2, "{stack:?}");
                    assert_eq!(
                        stack[0],
                        (self.underneath.source, self.underneath.v4.stack_item_id)
                    );
                    assert_eq!(stack[1].0, self.flash, "{stack:?}");
                    return;
                }
                Decision::ChooseEffectTargets { source, .. } if source == self.flash => {
                    Action::ChooseEffectTarget(Target::Object(self.metamorph))
                }
                Decision::CastSpellOrPass { .. } if self.state.stack.len() == 2 => Action::Pass,
                other => panic!("expected the Metamorph's copy choice: {other:?}"),
            };
            step(&mut self.state, action).unwrap();
        }
        panic!("copy choice was not issued");
    }

    /// Answers the copy choice from `initial_steps`, returning the world and
    /// the prepared-copy receipt's step and crossing.
    fn answer(&self, initial_steps: u64) -> (GameState, u64, bool) {
        let mut state = self.state.clone();
        start_at(&mut state, initial_steps);
        FIRST_PREPARED_CHARGE.set(None);
        late_writes_v1::take();
        step(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(self.donor)),
        )
        .unwrap();
        let (entrant, at, crossed) = FIRST_PREPARED_CHARGE.take().expect("prepared copy receipt");
        assert_eq!(entrant, self.metamorph);
        let writes = late_writes_v1::take();
        assert!(!writes.contains(&"copy resolution restore"), "{writes:?}");
        assert!(!writes.contains(&"Flash payment choice"), "{writes:?}");
        (state, at, crossed)
    }
}

/// The prepared-copy receipt (MeddlingMageEntryV1 with
/// JournalV1::NoncastCopyPrepared) is step 65,537 while the interpreter
/// runs Flash's effect: the halt names Flash, not the Brainstorm on the
/// stack under it, and Flash's payment choice is never issued.
#[test]
fn flash_metamorph_prepared_copy_crossing_names_flash_not_the_brainstorm_below() {
    let menu = FlashOverBrainstorm::new();
    let brainstorm = menu.underneath.source;
    assert_ne!(menu.flash, brainstorm);

    let (mut control, cost, pilot_crossed) = menu.answer(0);
    assert!(!pilot_crossed);
    assert_eq!(control.engine.halted, None);
    assert_eq!(control.objects.get(menu.metamorph).zone, Zone::Battlefield);
    assert_eq!(
        control.objects.get(menu.metamorph).card_def,
        control.objects.get(menu.donor).card_def
    );

    // The whole answer ends at step 65,536: it completes normally.
    let (at_limit, _, crossed_at_limit) =
        menu.answer(STEP_BOUND_V1 - steps_since_decision_v1(&control));
    assert!(!crossed_at_limit);
    assert_eq!(steps_since_decision_v1(&at_limit), STEP_BOUND_V1);
    assert_eq!(at_limit.engine.halted, None);
    assert_eq!(at_limit.engine.event_history, control.engine.event_history);
    assert_eq!(at_limit.state_hash(), control.state_hash());
    // The answer leaves Flash's payment choice pending in both runs. The
    // driver issues it from a low count; at the exact fit the next driver
    // call would continue the same interval, so it is not called there.
    for state in [&control, &at_limit] {
        assert!(
            matches!(
                state
                    .engine
                    .pending_effect
                    .as_ref()
                    .and_then(|pending| pending.choice.as_ref()),
                Some(crate::effect::PendingEffectChoice::ChooseOption { .. })
            ),
            "stack {:?}",
            stack_ids(state)
        );
    }
    let next = advance_until_decision(&mut control);
    assert!(
        matches!(next, Decision::ChooseEffectOption { source, .. } if source == menu.flash),
        "{next:?}"
    );

    // The receipt is step 65,536 (the next charge crosses) and 65,537.
    let (below, at, first_crossed) = menu.answer(STEP_BOUND_V1 - cost);
    assert_eq!((at, first_crossed), (STEP_BOUND_V1, false));
    let (mut crossed, at, first_crossed) = menu.answer(STEP_BOUND_V1 + 1 - cost);
    assert_eq!((at, first_crossed), (STEP_BOUND_V1 + 1, true));
    for state in [&below, &crossed] {
        assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
        assert_eq!(state.engine.halted, halted_at(menu.flash));
        // The crossing returns inside Flash's resolving-source scope, which
        // is not restored after it (the halt already names Flash).
        assert_eq!(
            state
                .engine
                .event_history
                .step_budget_v1()
                .staged_effect_source,
            Some(menu.flash)
        );
        // Nothing is pushed: the stack is a prefix of the one at the issued
        // choice, with the Brainstorm under Flash as it was.
        let issued = stack_ids(&menu.state);
        let stack = stack_ids(state);
        assert!(issued.starts_with(&stack), "{stack:?} {issued:?}");
        assert_eq!(
            stack.first(),
            Some(&(menu.underneath.source, menu.underneath.v4.stack_item_id))
        );
        assert_eq!(state.objects.get(brainstorm).zone, Zone::Stack);
    }
    assert!(
        matches!(crossed.engine.event_history.last(), Some(CommittedEvent::MeddlingMageEntryV1 { journal })
            if matches!(journal.as_ref(), JournalV1::NoncastCopyPrepared { copy }
                if copy.physical.source == menu.metamorph))
    );
    assert!(crossed.engine.pending_effect.is_none());
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: menu.flash,
        }
    );
}

// ---- 5b208a114: a suspended ordered graveyard batch keeps its held source -----

/// Two of one owner's cards enter the graveyard in one effect batch while
/// Pest Infestation's resolution is held outside the stack (the fixture of
/// graveyard_order_v1's quote test): the batch suspends for the owner's
/// order as an effect-batch operation. Returns the world at the issued
/// order choice, the held source and the two cards.
fn suspended_ordered_batch() -> (GameState, ObjectId, [ObjectId; 2]) {
    let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
        &[],
        &[],
        crate::rl::card_name,
        60_011,
        P0,
    );
    state.step = Step::Main1;
    put(&mut state, P1, "Island", Zone::Library);
    let held = put(&mut state, P0, "Pest Infestation", Zone::Hand);
    let cards = [
        put(&mut state, P0, "Island", Zone::Library),
        put(&mut state, P0, "Swamp", Zone::Library),
    ];
    assert!(state.stack.is_empty());
    let mut ctx = crate::effect::ExecCtx::no_targets(held, P0);
    ctx.stack_item_id = Some(crate::ids::StackItemId(1));
    crate::eternal_premodern_p3d_v1::enter_resolution(&mut state, &ctx);
    state.engine.event_history.take_step_budget_v1();
    crate::event::propose_and_commit_batch(
        &mut state,
        cards
            .iter()
            .map(|&card| ProposedEvent::zone_change(card, Zone::Graveyard))
            .collect(),
    );
    assert!(!state.engine.graveyard_order_v1.is_empty());
    assert_eq!(state.engine.halted, None);
    let Decision::ChooseEffectTargets {
        player,
        legal_targets,
        ..
    } = advance_until_decision(&mut state)
    else {
        panic!("the owner's order must suspend the batch");
    };
    assert_eq!(player, P0);
    assert_eq!(
        legal_targets,
        cards
            .iter()
            .copied()
            .map(Target::Object)
            .collect::<Vec<_>>()
    );
    (state, held, cards)
}

/// The order answer's replay crosses at its first receipt past the
/// suspended world's history. In memory each halt names the held source,
/// which the retained original keeps as transient evidence (r5 review
/// finding 5). A world restored from the checkpoint's bytes is a legacy
/// checkpoint without that evidence (R8): its halts name the source its own
/// world shows, here none (the stack is empty and nothing is pending), and
/// stop at the same receipts. The bytes carry no held source (round 13,
/// review finding B2).
#[test]
fn ordered_graveyard_replay_crossing_names_the_held_source_in_memory_and_the_legacy_source_restored(
) {
    let (live, held, cards) = suspended_ordered_batch();
    assert_ne!(held, ObjectId(0));
    let bytes = serde_json::to_vec(&live).unwrap();
    let mut restored: GameState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored.state_hash(), live.state_hash());
    assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
    // Issue the order choice in the restored world's own runtime.
    assert!(matches!(advance_until_decision(&mut restored),
        Decision::ChooseEffectTargets { player, .. } if player == P0));

    let answer =
        |state: &mut GameState| step(state, Action::ChooseEffectTarget(Target::Object(cards[1])));
    let mut halts = Vec::new();
    for (origin, source) in [(&live, held), (&restored, ObjectId(0))] {
        let fits = exact_fit(origin, answer);
        for card in cards {
            assert_eq!(fits.objects.get(card).zone, Zone::Graveyard);
        }
        assert!(fits.engine.graveyard_order_v1.is_empty());

        // The answer's replay rebuilds the batch's receipts in the chosen
        // order rather than appending past the suspended history, so every
        // charge of the answer is made the crossing in turn: each names this
        // world's source, with nothing charged after it.
        let mut pilot = origin.clone();
        start_at(&mut pilot, 0);
        answer(&mut pilot).unwrap();
        let cost = steps_since_decision_v1(&pilot);
        assert!(cost >= 1);
        let mut origin_halts = Vec::new();
        for remaining in 0..cost {
            let mut crossed = origin.clone();
            start_at(&mut crossed, STEP_BOUND_V1 - remaining);
            late_charges_v1::take();
            let stopped = answer(&mut crossed);
            let late = late_charges_v1::take();
            assert!(late.is_empty(), "crossing {remaining}: {late:?}");
            assert_eq!(
                steps_since_decision_v1(&crossed),
                STEP_BOUND_V1 + 1,
                "crossing {remaining}: {stopped:?}"
            );
            assert_eq!(
                crossed.engine.halted,
                halted_at(source),
                "crossing {remaining}: {stopped:?}"
            );
            let events = crossed.engine.event_history.len();
            assert_eq!(
                advance_until_decision(&mut crossed),
                Decision::Halted {
                    mechanic: UnsupportedMechanic::StepBoundExceeded,
                    source,
                }
            );
            assert_eq!(crossed.engine.event_history.len(), events);
            // The whole history at the halt, every receipt before the crossing
            // included.
            origin_halts.push(
                crossed
                    .engine
                    .event_history
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        halts.push(origin_halts);
    }
    // The same crossings and the same histories, receipt for receipt; only
    // the named source differs.
    assert_eq!(halts[0].len(), halts[1].len());
    for (crossing, (live, restored)) in halts[0].iter().zip(&halts[1]).enumerate() {
        assert_eq!(live, restored, "crossing {crossing}");
    }
}

/// Round 13, review finding B2: a suspended effect batch's checkpoint
/// serializes exactly main's `PendingV1` fields (main denies unknown
/// fields), with no held source, and a restore gives the same bytes and
/// diagnostic hash.
#[test]
fn suspended_effect_batch_checkpoint_bytes_have_only_the_merge_base_fields() {
    let (live, _held, _cards) = suspended_ordered_batch();
    let bytes = serde_json::to_vec(&live).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let pending = value
        .pointer("/engine/graveyard_order_v1/pending")
        .and_then(serde_json::Value::as_object)
        .expect("a suspended effect batch");
    let mut keys: Vec<&str> = pending.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["answers", "choice", "operation", "original"]);
    assert!(pending["operation"].get("EffectBatch").is_some());
    let restored: GameState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
    assert_eq!(
        restored.diagnostic_state_hash(),
        live.diagnostic_state_hash()
    );
    // The merge base's bytes and hash for the same fixture (main at
    // fefffe260; the round-13 report's b2-golden/ holds the generator, run
    // in a scratch worktree at that commit, never committed).
    assert_eq!(bytes.len(), 9888);
    assert_eq!(live.diagnostic_state_hash(), 0xe901_e1b0_9606_8e16);
}

/// Round 13, review finding B2, the driver path: Pest Infestation destroys
/// two of P1's artifacts in one batch inside its resolution, and P1 orders
/// them. Driver play suspends the batch inside the driver's own operation,
/// whose replay runs the resolution again, so the checkpoint is not an
/// effect batch and its bytes have only main's fields.
#[test]
fn driven_pest_infestation_order_checkpoint_is_the_drivers_operation() {
    let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
        &[],
        &[],
        crate::rl::card_name,
        60_011,
        P0,
    );
    state.step = Step::Main1;
    let first = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let second = put(&mut state, P1, "Mox Ruby", Zone::Battlefield);
    let spell = put(&mut state, P0, "Pest Infestation", Zone::Hand);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 4;
    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    let targets = [first, second];
    let mut picked = 0;
    let mut ordered = false;
    for _ in 0..32 {
        let decision = advance_until_decision(&mut state);
        let action = match &decision {
            Decision::ChooseTargets { legal_targets, .. } if picked < targets.len() => {
                let target = Target::Object(targets[picked]);
                assert!(legal_targets.contains(&target), "{decision:?}");
                picked += 1;
                Action::ChooseTarget(target)
            }
            Decision::ChooseTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            // Option 0 announces X equal to the number of targets.
            Decision::ChooseEffectOption { source, .. } if *source == spell => {
                Action::ChooseEffectOption(0)
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectTargets { player, .. } if *player == P1 => {
                ordered = true;
                break;
            }
            _ => panic!("unexpected decision before the order: {decision:?}"),
        };
        step(&mut state, action).unwrap();
    }
    assert!(
        ordered,
        "Pest Infestation's batch must suspend for P1's order"
    );
    let bytes = serde_json::to_vec(&state).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let pending = value
        .pointer("/engine/graveyard_order_v1/pending")
        .and_then(serde_json::Value::as_object)
        .expect("the order suspends a graveyard-order operation");
    let mut keys: Vec<&str> = pending.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["answers", "choice", "operation", "original"]);
    // The driver's own operation: Advance or Step, never an effect batch
    // (or a state-based-action operation).
    let operation = &pending["operation"];
    assert!(
        operation == "Advance" || operation.get("Step").is_some(),
        "{operation}"
    );
    let restored: GameState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
    assert_eq!(
        restored.diagnostic_state_hash(),
        state.diagnostic_state_hash()
    );
    // The merge base's bytes and hash for the same driven sequence (main at
    // fefffe260; generator in the round-13 report's b2-golden/).
    assert_eq!(bytes.len(), 10842);
    assert_eq!(state.diagnostic_state_hash(), 0xf799_73ce_4b93_7edb);
}

// ---- 906142cbf: a crossing in the attack tax stops the declaration ------------

/// Archon of Absolution taxes each attacker {1}. The first Forest the tax
/// payment taps is step 65,537: the payment stops (no second Forest, no
/// mana), the declaration records no attackers, and the halt names the
/// first attacker.
#[test]
fn archon_tax_payment_crossing_stops_the_declaration_at_the_first_attacker() {
    let mut state = world();
    let forests = [
        put(&mut state, P0, "Forest", Zone::Battlefield),
        put(&mut state, P0, "Forest", Zone::Battlefield),
    ];
    let attackers = [
        put(&mut state, P0, "Wild Mongrel", Zone::Battlefield),
        put(&mut state, P0, "Wild Mongrel", Zone::Battlefield),
    ];
    let archon = put(&mut state, P1, "Archon of Absolution", Zone::Battlefield);
    assert_ne!(archon, ObjectId(0));
    state.step = Step::DeclareAttackers;
    assert_eq!(
        crate::eternal_sideboard_s1j_v1::attack_cost_per_creature(&state),
        1
    );
    let pool = state.players[0].mana_pool;

    let (fits, crossed) = bounded(
        &state,
        attackers[0],
        |s| apply_declare_attackers(s, attackers.to_vec()),
        |event| matches!(event, CommittedEvent::Tap { object } if forests.contains(object)),
    );
    assert_eq!(fits.engine.combat.attackers, attackers.to_vec());
    assert!(fits.engine.combat.attackers_declared);
    assert!(forests
        .iter()
        .all(|&forest| fits.objects.get(forest).tapped));
    assert_eq!(fits.players[0].mana_pool, pool);

    // The attackers were tapped by the declaration before the tax.
    assert!(attackers
        .iter()
        .all(|&attacker| crossed.objects.get(attacker).tapped));
    assert_eq!(
        forests
            .iter()
            .filter(|&&forest| crossed.objects.get(forest).tapped)
            .count(),
        1
    );
    assert_eq!(crossed.players[0].mana_pool, pool);
    assert!(!matches!(
        crossed.engine.event_history.last(),
        Some(CommittedEvent::ManaAdded { .. })
    ));
    assert!(crossed.engine.combat.attackers.is_empty());
    assert!(!crossed.engine.combat.attackers_declared);
}

/// The same payment with a mana Aura (#1521): one Forest under a black
/// Utopia Sprawl pays {2}. A crossing at its tap, at its green or at the
/// Aura's black stops the declaration there, and no mana is spent.
#[test]
fn issue1521_aura_mana_crossing_stops_the_declaration_before_it_is_spent() {
    use ManaColor::{B, G};
    let mut state = world();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let sprawl = put(&mut state, P0, "Utopia Sprawl", Zone::Battlefield);
    let host = link(&state, forest);
    let aura = &mut state.objects.get_mut(sprawl).v4;
    aura.attached_to = Some(host);
    aura.chosen_color = Some(B);
    state.objects.get_mut(forest).attachments.push(sprawl);
    let attackers = [
        put(&mut state, P0, "Wild Mongrel", Zone::Battlefield),
        put(&mut state, P0, "Wild Mongrel", Zone::Battlefield),
    ];
    put(&mut state, P1, "Archon of Absolution", Zone::Battlefield);
    state.step = Step::DeclareAttackers;
    let made = |color| CommittedEvent::ManaAdded {
        player: P0,
        colors: vec![color],
    };
    let empty = state.players[0].mana_pool;
    for (receipt, green, black) in [
        (CommittedEvent::Tap { object: forest }, 0, 0),
        (made(G), 1, 0),
        (made(B), 1, 1),
    ] {
        let (fits, crossed) = bounded(
            &state,
            attackers[0],
            |s| apply_declare_attackers(s, attackers.to_vec()),
            |event| *event == receipt,
        );
        assert_eq!(fits.engine.combat.attackers, attackers.to_vec());
        assert_eq!(fits.players[0].mana_pool, empty);
        assert!(crossed.objects.get(forest).tapped);
        assert!(crossed.engine.combat.attackers.is_empty());
        assert!(!crossed.engine.combat.attackers_declared);
        let mut pool = empty;
        pool[G.pool_index()] += green;
        pool[B.pool_index()] += black;
        assert_eq!(crossed.players[0].mana_pool, pool, "{receipt:?}");
    }
}

// ---- 96b7c8b05: a ninjutsu entry crossing skips the combat scan ---------------

/// Wild Mongrel attacks Karn, Scion of Urza; Fallen Shinobi's ninjutsu
/// returns it. Fallen Shinobi's zone change onto the battlefield is step
/// 65,537: the halt names Fallen Shinobi, and no combat record follows it
/// (not tapped, not attacking, and no attack on Karn inherited from the
/// returned attacker).
#[test]
fn ninjutsu_entry_crossing_inherits_no_attack_target() {
    let mut state = world();
    let attacker = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    let karn = put(&mut state, P1, "Karn, Scion of Urza", Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, karn, 5);
    let karn_link = link(&state, karn);

    state.step = Step::DeclareAttackers;
    apply_declare_attackers(&mut state, vec![attacker]).unwrap();
    assert!(matches!(crate::attack_target_v1::decision(&state),
        Some(Decision::ChooseAttackTarget { attacker: choosing, candidates, .. })
            if choosing == attacker && candidates.contains(&Target::Object(karn))));
    crate::attack_target_v1::answer(&mut state, Target::Object(karn)).unwrap();
    assert_eq!(
        crate::attack_target_v1::attacked_planeswalker(&state, attacker),
        Some(karn_link)
    );
    state.step = Step::DeclareBlockers;
    apply_declare_blockers(&mut state, Vec::new()).unwrap();

    let shinobi = put(&mut state, P0, "Fallen Shinobi", Zone::Hand);
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    begin_activation(&mut state, P0, shinobi, 0);
    apply_choose_cost_target(&mut state, attacker).unwrap();
    finalize_activation(&mut state);
    assert_eq!(state.engine.halted, None);
    assert_eq!(state.objects.get(attacker).zone, Zone::Hand);
    let item = state.stack.last().unwrap();
    assert_eq!(item.source, shinobi);
    assert_eq!(
        crate::standard_cards_v1::ninjutsu_target(&state, Some(item.v4.stack_item_id)),
        Some(karn_link)
    );

    let (fits, crossed) = bounded(
        &state,
        shinobi,
        resolve_top_of_stack,
        moved(shinobi, Zone::Hand, Zone::Battlefield),
    );
    assert!(fits.engine.combat.attackers.contains(&shinobi));
    assert!(fits.objects.get(shinobi).tapped);
    assert_eq!(
        crate::attack_target_v1::attacked_planeswalker(&fits, shinobi),
        Some(karn_link)
    );

    assert_eq!(crossed.objects.get(shinobi).zone, Zone::Battlefield);
    assert!(!crossed.objects.get(shinobi).tapped);
    assert!(!crossed.engine.combat.attackers.contains(&shinobi));
    assert_eq!(
        crate::attack_target_v1::attacked_planeswalker(&crossed, shinobi),
        None
    );
}
