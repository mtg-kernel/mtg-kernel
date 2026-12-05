use super::*;
use crate::engine::{self, Action, Decision};
use crate::event::CommittedEvent;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn id(name: &str) -> u16 {
    crate::card_def::card_id_by_name(name).unwrap()
}

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(
        &[
            id("Lightning Bolt"),
            id("Island"),
            id("Forest"),
            id("Sol Ring"),
            id("Plains"),
        ],
        &[id("Island"); 4],
        crate::rl::card_name,
        17,
    );
    state.step = crate::state::Step::Main1;
    state
}

/// The stack item of `source`'s resolving spell or ability. A nonspell item
/// is the production trigger candidate (`pending_trigger_stack_candidate`)
/// of a source-bound trigger, with the ability's kind. A spell item carries
/// no ability source contract and no inline program, as a cast spell does.
fn resolving_item(state: &GameState, source: ObjectId, kind: StackItemKind) -> StackItem {
    assert_ne!(source, ObjectId(0));
    let contract = AbilitySourceContractV4::capture(state, source);
    let trigger =
        crate::eternal_cards_v1::delayed_trigger(contract, P0, EffectOp::Sequence(vec![]));
    let mut item = engine::pending_trigger_stack_candidate(state, &trigger).unwrap();
    item.kind = kind;
    if kind == StackItemKind::Spell {
        item.inline_effect = None;
        item.v4.ability_source_contract = None;
    }
    item
}

/// The context the resolution driver builds for `item`
/// (`engine::resolution_exec_ctx_v1`). Its two driver inputs have their
/// defaults here, as in the driver for these fixtures: no item program has
/// a native damage op (so no Niv-Mizzet damage origin), and every target
/// still has its chosen copiable values (so no copy-legal slot).
fn context(state: &GameState, item: &StackItem) -> ExecCtx {
    assert!(event::niv_damage_origin_for_saved_item_v1(state, item).is_none());
    let legal = vec![true; item.targets.len()];
    assert!(engine::copy_legal_targets_v1(state, item, &legal).is_empty());
    engine::resolution_exec_ctx_v1(state, item, None, Vec::new())
}

/// The context of `source`'s resolving spell or ability of `kind`, with no
/// targets.
fn ability(state: &GameState, source: ObjectId, kind: StackItemKind) -> ExecCtx {
    context(state, &resolving_item(state, source, kind))
}

/// The context the resolution driver builds for the real stack item `item`,
/// read while the item is still on top, with the driver's own inputs: the
/// Niv-Mizzet damage origin reader and the copy-legal target slots (every
/// target is legal in these fixtures).
fn driver_context(state: &GameState, item: &StackItem) -> ExecCtx {
    assert_eq!(state.stack.last(), Some(item));
    let niv = event::niv_damage_origin_for_resolving_item_v1(state, item);
    let legal = vec![true; item.targets.len()];
    let copy_legal = engine::copy_legal_targets_v1(state, item, &legal);
    engine::resolution_exec_ctx_v1(state, item, niv, copy_legal)
}

fn target(state: &GameState, item: &mut StackItem, object: ObjectId) {
    let target = Target::Object(object);
    item.targets.push(target);
    item.v4
        .target_contracts
        .push(StackTargetContractV4::capture(state, target));
}

fn binding(state: &GameState, object: ObjectId) -> EffectObjectBinding {
    let live = state.objects.get(object);
    EffectObjectBinding {
        object,
        expected_zone: live.zone,
        expected_zone_change_count: live.zone_change_count,
    }
}

fn moved(card: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: f, to: t, .. }
        if *object == card && *f == from && *t == to)
    }
}

fn created(name: &str) -> impl Fn(&CommittedEvent) -> bool {
    let def = id(name);
    move |event| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == def)
}

fn tokens(state: &GameState, name: &str) -> Vec<ObjectId> {
    state
        .objects
        .iter()
        .filter_map(|(object, live)| {
            (live.zone == Zone::Battlefield && live.name == name).then_some(object)
        })
        .collect()
}

fn assert_source(state: &GameState, source: ObjectId) {
    assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
    assert_eq!(
        state.engine.halted,
        Some((
            crate::engine::UnsupportedMechanic::StepBoundExceeded,
            source
        ))
    );
}

fn native_boundary(
    origin: &GameState,
    ctx: &ExecCtx,
    op: EffectOp,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let (fit, crossed, _) = native_boundary_with_work(origin, ctx, op, receipt);
    (fit, crossed)
}

fn native_boundary_with_work(
    origin: &GameState,
    ctx: &ExecCtx,
    op: EffectOp,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState, Vec<&'static str>) {
    let run = |state: &mut GameState| try_execute_v1(&op, ctx, state);
    let mut control = origin.clone();
    start_at(&mut control, 0);
    run(&mut control).unwrap();
    assert!(control.engine.halted.is_none());
    let cost = steps_since_decision_v1(&control);
    assert!((1..=128).contains(&cost));

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    run(&mut fit).unwrap();
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.state_hash(), control.state_hash());
    assert_eq!(fit.engine.event_history, control.engine.event_history);

    let (_, (mut crossed, (result, work))) = around_receipt(
        origin,
        |state| {
            late_writes_v1::take();
            let result = run(state);
            (result, late_writes_v1::take())
        },
        receipt,
    );
    assert!(result.is_err());
    assert_source(&crossed, ctx.source);
    let len = crossed.engine.event_history.len();
    let hash = crossed.state_hash();
    assert!(run(&mut crossed).is_err());
    assert_source(&crossed, ctx.source);
    assert_eq!(crossed.engine.event_history.len(), len);
    assert_eq!(crossed.state_hash(), hash);
    (fit, crossed, work)
}

#[test]
fn enduring_return_stops_before_marking_the_new_incarnation() {
    let mut state = world();
    let source = put(&mut state, P0, "Enduring Innocence", Zone::Battlefield);
    let ctx = ability(&state, source, StackItemKind::TriggeredAbility);
    event::try_propose_and_commit(
        &mut state,
        event::ProposedEvent::zone_change(source, Zone::Graveyard),
    )
    .unwrap();
    let (fit, crossed) = native_boundary(
        &state,
        &ctx,
        EffectOp::ReturnSourceAsEnduringEnchantment,
        moved(source, Zone::Graveyard, Zone::Battlefield),
    );
    assert!(fit.objects.get(source).v4.enduring_enchantment_v1);
    assert!(!crossed.objects.get(source).v4.enduring_enchantment_v1);
}

#[test]
fn unearth_stops_before_marking_the_new_incarnation() {
    let mut state = world();
    let source = put(&mut state, P0, "Phyrexian Dragon Engine", Zone::Graveyard);
    let ctx = ability(&state, source, StackItemKind::ActivatedAbility);
    let (fit, crossed) = native_boundary(
        &state,
        &ctx,
        EffectOp::ReturnSourceFromGraveyardUnearthed,
        moved(source, Zone::Graveyard, Zone::Battlefield),
    );
    assert!(fit.objects.get(source).v4.unearthed_v1);
    assert!(!crossed.objects.get(source).v4.unearthed_v1);
}

#[test]
fn confidant_stops_before_the_hand_reveal_and_life_loss() {
    let mut state = world();
    let source = put(&mut state, P0, "Dark Confidant", Zone::Battlefield);
    let top = state.players[0].library[0];
    assert_eq!(state.objects.get(top).card_def, id("Lightning Bolt"));
    let (fit, crossed) = native_boundary(
        &state,
        &ability(&state, source, StackItemKind::TriggeredAbility),
        EffectOp::RevealTopCardToHandLoseLifeEqualToManaValue,
        moved(top, Zone::Library, Zone::Hand),
    );
    assert_eq!(fit.players[0].life, state.players[0].life - 1);
    assert!(fit
        .known_hand_cards(P1, P0)
        .iter()
        .any(|entry| entry.object == top));
    assert_eq!(crossed.players[0].life, state.players[0].life);
    assert!(crossed.known_hand_cards(P1, P0).is_empty());
}

#[test]
fn incubate_stops_before_the_counter_placement() {
    let mut state = world();
    let source = put(&mut state, P0, "Sunfall", Zone::Hand);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let item = state.stack.last().unwrap();
    assert_eq!((item.source, item.kind), (source, StackItemKind::Spell));
    let ctx = driver_context(&state, item);
    let (fit, crossed, work) = native_boundary_with_work(
        &state,
        &ctx,
        EffectOp::Incubate { amount: 2 },
        created("Incubator Token"),
    );
    assert!(!work.contains(&"incubate token lookup"), "{work:?}");
    let token = tokens(&fit, "Incubator Token")[0];
    assert_eq!(fit.objects.get(token).counters.plus1_plus1, 2);
    assert_eq!(crossed.objects.get(token).counters.plus1_plus1, 0);
}

#[test]
fn warp_stops_before_granting_cast_permission() {
    let mut state = world();
    let source = put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    state.objects.get_mut(source).v4.warped_v1 = true;
    let op = EffectOp::WarpExileBoundObject {
        object: binding(&state, source),
    };
    let (fit, crossed) = native_boundary(
        &state,
        &ability(&state, source, StackItemKind::TriggeredAbility),
        op,
        moved(source, Zone::Battlefield, Zone::Exile),
    );
    assert!(fit
        .engine
        .exile_play_permissions
        .iter()
        .any(|permission| permission.object == source));
    assert!(crossed.engine.exile_play_permissions.is_empty());
}

#[test]
fn attacking_token_stops_before_tapping_or_joining_combat() {
    let mut state = world();
    let source = put(&mut state, P0, "Gut, True Soul Zealot", Zone::Battlefield);
    state.step = crate::state::Step::DeclareAttackers;
    state.engine.combat.attackers_declared = true;
    let (fit, crossed) = native_boundary(
        &state,
        &ability(&state, source, StackItemKind::TriggeredAbility),
        EffectOp::CreateTokenTappedAndAttacking {
            token_def: id("Skeleton Token"),
        },
        created("Skeleton Token"),
    );
    let skeleton = tokens(&fit, "Skeleton Token")[0];
    assert!(fit.objects.get(skeleton).tapped && fit.engine.combat.attackers.contains(&skeleton));
    assert!(!crossed.objects.get(skeleton).tapped);
    assert!(!crossed.engine.combat.attackers.contains(&skeleton));
}

#[test]
fn get_lost_stops_after_the_first_map() {
    let mut state = world();
    let source = put(&mut state, P0, "Get Lost", Zone::Hand);
    let creature = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let mut item = resolving_item(&state, source, StackItemKind::Spell);
    target(&state, &mut item, creature);
    let ctx = context(&state, &item);
    let (fit, crossed) = native_boundary(
        &state,
        &ctx,
        EffectOp::DestroyObjectThenCreateTokens {
            object: ObjectRef::Target(0),
            token_def: id("Map Token"),
            count: 2,
        },
        created("Map Token"),
    );
    assert_eq!(tokens(&fit, "Map Token").len(), 2);
    assert_eq!(tokens(&crossed, "Map Token").len(), 1);
}

#[test]
fn living_weapon_stops_before_the_germ_attachment() {
    let mut state = world();
    let source = put(&mut state, P0, "Kaldra Compleat", Zone::Battlefield);
    let (fit, crossed) = native_boundary(
        &state,
        &ability(&state, source, StackItemKind::TriggeredAbility),
        EffectOp::CreateTokenAndAttachSource {
            token_def: id("Phyrexian Germ Token"),
        },
        created("Phyrexian Germ Token"),
    );
    let germ = tokens(&fit, "Phyrexian Germ Token")[0];
    assert_eq!(fit.objects.get(source).v4.attached_to.unwrap().object, germ);
    assert!(crossed.objects.get(source).v4.attached_to.is_none());
}

#[test]
fn treasure_creation_propagates_before_the_next_instruction() {
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let top = state.players[1].library[0];
    let op = EffectOp::StandardV1(crate::standard_cards_v1::StandardOpV1::EternalV1(
        crate::eternal_cards_v1::EternalOpV1::E7bV1(
            crate::eternal_vintage_e7b_v1::E7bOpV1::RagavanV1,
        ),
    ));
    let (fit, crossed) = native_boundary(
        &state,
        &ability(&state, source, StackItemKind::TriggeredAbility),
        op,
        created("Treasure Token"),
    );
    assert_eq!(fit.objects.get(top).zone, Zone::Exile);
    assert_eq!(crossed.objects.get(top).zone, Zone::Library);
    assert!(crossed.engine.exile_play_permissions.is_empty());
}

#[test]
fn leyline_binding_stops_before_writing_either_link() {
    let mut state = world();
    let source = put(&mut state, P0, "Leyline Binding", Zone::Battlefield);
    let target_card = put(&mut state, P1, "Goblin Bombardment", Zone::Battlefield);
    let mut item = resolving_item(&state, source, StackItemKind::TriggeredAbility);
    target(&state, &mut item, target_card);
    let ctx = context(&state, &item);
    let (fit, crossed) = native_boundary(
        &state,
        &ctx,
        EffectOp::ExileTargetLinkedToSource {
            object: ObjectRef::Target(0),
        },
        moved(target_card, Zone::Battlefield, Zone::Exile),
    );
    assert_eq!(fit.engine.linked_exile_records.len(), 1);
    assert_eq!(
        fit.objects.get(target_card).v4.exiled_by.unwrap().object,
        source
    );
    assert!(crossed.engine.linked_exile_records.is_empty());
    assert!(crossed.objects.get(target_card).v4.exiled_by.is_none());
}

#[test]
fn saga_exile_stops_before_the_transformed_return() {
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Fable of the Mirror-Breaker",
        Zone::Battlefield,
    );
    let (fit, crossed) = native_boundary(
        &state,
        &ability(&state, source, StackItemKind::TriggeredAbility),
        EffectOp::TransformSagaSource,
        moved(source, Zone::Battlefield, Zone::Exile),
    );
    assert_eq!(fit.objects.get(source).zone, Zone::Battlefield);
    assert_eq!(fit.objects.get(source).v4.face_index, 1);
    assert_eq!(crossed.objects.get(source).zone, Zone::Exile);
    assert_eq!(crossed.objects.get(source).v4.face_index, 0);
}

fn act(state: &mut GameState, action: Action) {
    engine::issue_and_step_for_test(state, action).unwrap();
}

/// Answer an issued choice and remove exactly its public resolving row, as
/// the engine does before resuming. Meter the actual ready frames from here.
fn answered_target(
    state: &mut GameState,
    source: ObjectId,
    selected: ObjectId,
    trigger_target: Option<Target>,
) {
    for _ in 0..40 {
        let decision = engine::advance_until_decision(state);
        let action = match decision {
            Decision::ChooseEffectTargets {
                source: item,
                legal_targets,
                ..
            } if item == source => {
                let target = Target::Object(selected);
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
                engine::step(state, Action::ChooseEffectTarget(target)).unwrap();
                let pending = state.engine.pending_effect.as_ref().unwrap();
                assert!(pending.choice.is_none());
                assert_eq!(state.stack.last(), Some(&pending.resolving_item));
                state.stack.pop().unwrap();
                return;
            }
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = trigger_target.unwrap_or(legal_targets[0]);
                assert!(legal_targets.contains(&target));
                Action::ChooseTarget(target)
            }
            Decision::ChooseEffectOption {
                option_count: 2, ..
            } => Action::ChooseEffectOption(1),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            other => panic!("expected the printed target choice, got {other:?}"),
        };
        engine::step(state, action).unwrap();
    }
    panic!("target choice was not issued");
}

fn fit_frame(
    origin: &GameState,
    run: impl Fn(&mut GameState) -> Result<ResumableProgress, String>,
) -> (GameState, u64) {
    let mut control = origin.clone();
    start_at(&mut control, 0);
    let expected = run(&mut control).unwrap();
    assert!(control.engine.halted.is_none());
    let cost = steps_since_decision_v1(&control);
    assert!((1..=128).contains(&cost));
    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(run(&mut fit).unwrap(), expected);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.state_hash(), control.state_hash());
    assert_eq!(fit.engine.event_history, control.engine.event_history);
    (fit, cost)
}

fn live_frame_boundary(
    state: &GameState,
    source: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let (fit, _) = fit_frame(state, drive_resumable_inner);
    let (_, (crossed, (result, writes))) = around_receipt(
        state,
        |state| {
            late_writes_v1::take();
            let result = drive_resumable_inner(state);
            (result, late_writes_v1::take())
        },
        receipt,
    );
    assert!(
        !writes.contains(&"hand-to-library next selection"),
        "{writes:?}"
    );
    assert!(result.is_err());
    assert_source(&crossed, source);
    assert!(crossed.engine.pending_effect.is_none());
    (fit, crossed)
}

/// The selected receipt belongs to a private transaction. A crossed copy
/// cannot publish its history. In these one-frame fixtures, verify on the
/// fit control that every other charge is an actual receipt, then address
/// that receipt by its observed offset in the committed transaction.
fn staged_frame_boundary(
    origin: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> Result<ResumableProgress, String>,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let (fit, cost) = fit_frame(origin, &run);
    let start = origin.engine.event_history.len();
    let receipts = fit.engine.event_history.range_v2(start..);
    assert_eq!(1 + receipts.len() as u64, cost);
    let ordinal = 2 + receipts
        .iter()
        .position(receipt)
        .expect("selected move committed") as u64;
    let mut below = origin.clone();
    start_at(&mut below, STEP_BOUND_V1 - ordinal);
    let next = run(&mut below);
    if cost == ordinal {
        assert!(next.is_ok());
        assert_eq!(steps_since_decision_v1(&below), STEP_BOUND_V1);
        assert!(below.engine.halted.is_none());
    } else {
        assert!(next.is_err());
        assert_source(&below, source);
    }

    let mut crossed = origin.clone();
    start_at(&mut crossed, STEP_BOUND_V1 + 1 - ordinal);
    crate::step_bound_v1::late_charges_v1::take();
    crate::step_bound_v1::late_writes_v1::take();
    assert!(run(&mut crossed).is_err());
    assert_source(&crossed, source);
    assert!(crate::step_bound_v1::late_charges_v1::take().is_empty());
    assert!(!crate::step_bound_v1::late_writes_v1::take().contains(&"searched hand reveal"));
    assert_eq!(crossed.engine.event_history, origin.engine.event_history);
    assert_eq!(crossed.legacy_rng(), origin.legacy_rng());
    assert!(crossed.engine.pending_effect.is_none());
    (fit, crossed)
}

#[test]
fn scalelord_stops_before_attaching_the_returned_aura() {
    let mut state = world();
    let lord = put(&mut state, P0, "Guardian Scalelord", Zone::Battlefield);
    let aura = put(&mut state, P0, "Animate Dead", Zone::Graveyard);
    let host = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.step = crate::state::Step::DeclareAttackers;
    act(&mut state, Action::DeclareAttackers(vec![lord]));
    answered_target(&mut state, lord, host, Some(Target::Object(aura)));
    let (fit, crossed) = live_frame_boundary(
        &state,
        lord,
        moved(aura, Zone::Graveyard, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(aura).v4.attached_to.unwrap().object, host);
    assert!(crossed.objects.get(aura).v4.attached_to.is_none());
    assert!(!crossed.objects.get(host).attachments.contains(&aura));
}

#[test]
fn jace_stops_before_the_next_hand_selection() {
    let mut state = world();
    let jace = put(&mut state, P0, "Jace, the Mind Sculptor", Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, jace, 3);
    let chosen = state.players[0].library[1];
    act(&mut state, Action::ActivateAbility(jace, 1));
    answered_target(&mut state, jace, chosen, None);
    let (fit, crossed) =
        live_frame_boundary(&state, jace, moved(chosen, Zone::Hand, Zone::Library));
    assert_eq!(fit.players[0].library[0], chosen);
    assert!(fit.engine.pending_effect.as_ref().unwrap().choice.is_some());
    assert!(crossed.engine.pending_effect.is_none());
}

#[test]
fn spellseeker_discards_the_crossed_move_before_reveal_and_shuffle() {
    let mut state = world();
    let seeker = put(&mut state, P0, "Spellseeker", Zone::Hand);
    let target = put(&mut state, P0, "Mana Drain", Zone::Library);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    act(&mut state, Action::CastSpell(seeker));
    answered_target(&mut state, seeker, target, None);
    let (fit, crossed) = staged_frame_boundary(
        &state,
        seeker,
        drive_resumable_inner,
        moved(target, Zone::Library, Zone::Hand),
    );
    assert!(fit
        .known_hand_cards(P1, P0)
        .iter()
        .any(|entry| entry.object == target));
    assert_eq!(crossed.objects.get(target).zone, Zone::Library);
    assert_eq!(crossed.hand_knowledge, state.hand_knowledge);
}

#[test]
fn sculler_stops_before_recording_the_exile_link() {
    let mut state = world();
    let sculler = put(&mut state, P0, "Tidehollow Sculler", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    put(&mut state, P1, "Sol Ring", Zone::Hand);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    act(&mut state, Action::CastSpell(sculler));
    answered_target(&mut state, sculler, bolt, Some(Target::Player(P1)));
    let (fit, crossed) = live_frame_boundary(&state, sculler, moved(bolt, Zone::Hand, Zone::Exile));
    assert_eq!(fit.objects.get(bolt).v4.exiled_by.unwrap().object, sculler);
    assert_eq!(fit.engine.linked_exile_records.len(), 1);
    assert!(crossed.objects.get(bolt).v4.exiled_by.is_none());
    assert!(crossed.engine.linked_exile_records.is_empty());
}

#[test]
fn narset_stops_before_revealing_the_selected_hand_card() {
    let mut state = world();
    let narset = put(&mut state, P0, "Narset, Parter of Veils", Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, narset, 5);
    let selected = state.players[0].library[3];
    act(&mut state, Action::ActivateAbility(narset, 0));
    answered_target(&mut state, narset, selected, None);
    let (fit, crossed) =
        live_frame_boundary(&state, narset, moved(selected, Zone::Library, Zone::Hand));
    assert!(fit
        .known_hand_cards(P1, P0)
        .iter()
        .any(|entry| entry.object == selected));
    assert!(crossed.known_hand_cards(P1, P0).is_empty());
}

#[test]
fn fabled_passage_discards_the_crossed_entry_before_the_land_count() {
    let mut state = world();
    let passage = put(&mut state, P0, "Fabled Passage", Zone::Battlefield);
    for _ in 0..3 {
        put(&mut state, P0, "Island", Zone::Battlefield);
    }
    let forest = state.players[0].library[2];
    act(&mut state, Action::ActivateAbility(passage, 0));
    answered_target(&mut state, passage, forest, None);
    let (fit, crossed) = staged_frame_boundary(
        &state,
        passage,
        drive_resumable_inner,
        moved(forest, Zone::Library, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(forest).zone, Zone::Battlefield);
    assert!(!fit.objects.get(forest).tapped);
    assert_eq!(crossed.objects.get(forest).zone, Zone::Library);
    assert_eq!(
        crate::eternal_premodern_p3d_v1::resolving_ability_source(&crossed)
            .unwrap()
            .source,
        passage
    );
}

#[test]
fn entomb_discards_the_crossed_graveyard_move_before_shuffle() {
    let mut state = world();
    let spell = put(&mut state, P0, "Entomb", Zone::Hand);
    let target = state.players[0].library[3];
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    act(&mut state, Action::CastSpell(spell));
    answered_target(&mut state, spell, target, None);
    let (fit, crossed) = staged_frame_boundary(
        &state,
        spell,
        drive_resumable_inner,
        moved(target, Zone::Library, Zone::Graveyard),
    );
    assert_eq!(fit.objects.get(target).zone, Zone::Graveyard);
    assert_eq!(crossed.players[0].library, state.players[0].library);
}

#[test]
fn hideaway_discards_the_transaction_at_exile_and_at_the_first_bottom_move() {
    let mut state = world();
    let isle = put(&mut state, P0, "Shelldock Isle", Zone::Hand);
    let chosen = state.players[0].library[2];
    let first_rest = state.players[0].library[0];
    act(&mut state, Action::PlayLand(isle));
    answered_target(&mut state, isle, chosen, None);
    for (card, destination) in [(chosen, Zone::Exile), (first_rest, Zone::Library)] {
        let (fit, crossed) = staged_frame_boundary(
            &state,
            isle,
            drive_resumable_inner,
            moved(card, Zone::Library, destination),
        );
        assert_eq!(fit.objects.get(chosen).zone, Zone::Exile);
        assert!(fit.objects.get(chosen).v4.face_down_v1.is_some());
        assert!(crossed.objects.get(chosen).v4.face_down_v1.is_none());
        assert_eq!(crossed.players[0].library, state.players[0].library);
    }
}

#[test]
fn etali_stops_the_until_hit_scan_on_its_first_exile() {
    let mut state = world();
    let etali = put(&mut state, P0, "Etali, Primal Conqueror", Zone::Hand);
    // Put a land in front of the hit to require a second iteration.
    state.players[0].library.swap(0, 1);
    let land = state.players[0].library[0];
    event::try_propose_and_commit(
        &mut state,
        event::ProposedEvent::zone_change(etali, Zone::Battlefield),
    )
    .unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let item = state
        .stack
        .last()
        .cloned()
        .expect("Etali's ETB is on the stack");
    assert_eq!(item.source, etali);
    let ctx = driver_context(&state, &item);
    // The driver pops the row before it begins the resolution.
    assert_eq!(state.stack.pop().as_ref(), Some(&item));
    let op = item.inline_effect.as_ref().unwrap();
    let run = |state: &mut GameState| begin_resumable_resolution(op, &ctx, item.clone(), state);
    let (fit, crossed) =
        staged_frame_boundary(&state, etali, run, moved(land, Zone::Library, Zone::Exile));
    assert_eq!(fit.objects.get(land).zone, Zone::Exile);
    assert_eq!(crossed.players[0].library, state.players[0].library);
    assert_eq!(crossed.players[1].library, state.players[1].library);
}

#[test]
fn binding_owns_the_crossing_while_bombardments_paid_activation_is_underneath() {
    let mut state = world();
    let bombardment = put(&mut state, P1, "Goblin Bombardment", Zone::Battlefield);
    let fodder = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let binding = put(&mut state, P0, "Leyline Binding", Zone::Hand);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 5;
    state.priority_player = P1;
    act(&mut state, Action::ActivateAbility(bombardment, 0));
    let mut cast_binding = false;
    for _ in 0..40 {
        let decision = engine::advance_until_decision(&mut state);
        let action = match decision {
            Decision::ChooseCostTargets { candidates, .. } if candidates.contains(&fodder) => {
                Action::ChooseCostTarget(fodder)
            }
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = if cast_binding {
                    Target::Object(bombardment)
                } else {
                    Target::Player(P0)
                };
                assert!(legal_targets.contains(&target));
                Action::ChooseTarget(target)
            }
            Decision::CastSpellOrPass { player: P0, .. } if !cast_binding => {
                assert_eq!(state.stack.last().unwrap().source, bombardment);
                cast_binding = true;
                Action::CastSpell(binding)
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.last().is_some_and(|item| {
                    item.source == binding && item.kind == StackItemKind::TriggeredAbility
                }) =>
            {
                let item = state.stack.last().cloned().unwrap();
                let ctx = driver_context(&state, &item);
                assert_eq!((ctx.source, ctx.controller), (binding, P0));
                // The driver pops the row before it runs the program.
                assert_eq!(state.stack.pop().as_ref(), Some(&item));
                assert_eq!(state.stack.last().unwrap().source, bombardment);
                let program = item.inline_effect.unwrap();
                let (fit, crossed) = native_boundary(&state, &ctx, program, |event| {
                    matches!(event, CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source }
                        if damage_source.source.source == bombardment)
                });
                assert_eq!(fit.objects.get(bombardment).zone, Zone::Exile);
                assert_eq!(
                    fit.objects.get(bombardment).v4.exiled_by.unwrap().object,
                    binding
                );
                assert_eq!(crossed.objects.get(bombardment).zone, Zone::Battlefield);
                assert!(crossed.engine.linked_exile_records.is_empty());
                assert!(crossed.objects.get(bombardment).v4.exiled_by.is_none());
                return;
            }
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            other => panic!("expected the paid activation or Binding's response, got {other:?}"),
        };
        engine::step(&mut state, action).unwrap();
    }
    panic!("Binding's triggered ability did not reach the stack");
}
