//! #1151 (lead rulings 2026-12-08 item 3 and 2026-12-10): copy-entry
//! provenance places stack identities in time by history position, never by
//! `StackItemId` number. A B21 rebuild renumbers stack identities
//! consistently but may reverse their order, so a numeric order check could
//! refuse a genuine game after a rebuild.
//!
//! Each test plays a genuine game in which a Phyrexian Metamorph enters as
//! a copy of a donor whose copy or animation is recorded with a stack
//! identity: Saheeli, Sublime Artificer's -2, Absorbing Man's trigger,
//! Vaultborn Tyrant's death copy and Creeping Tar Pit's animation, each
//! with a cast recorded on the other side of that identity. The game is
//! then rebuilt under B21's seeds 1 to 3 and a full reversal of every stack
//! identity it names: the Metamorph's copy entry keeps passing
//! `meddling_mage_entry::validate_retained` (run on every advance), and the
//! rebuilt session offers the live menu.

use super::*;
use crate::engine::OptionalCostChoice;
use crate::event::CommittedEvent;
use crate::state::Target;

/// The live decision, which must not be a halt.
fn next_v1(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}\nlast event: {:?}\nstack: {:#?}",
        state.engine.event_history.last(),
        state.stack
    );
    decision
}

/// Answers the decision the driver issues for this world.
fn act_v1(state: &mut GameState, action: Action) {
    let _ = engine::advance_until_decision(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// The first legal answer: the first target or option, finishing a
/// selection that may finish, declining a Boolean, a kicker or a cost.
fn first_answer_v1(decision: &Decision) -> Action {
    match decision.clone() {
        Decision::CastSpellOrPass { .. } => Action::Pass,
        Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
        Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
        Decision::OrderTriggers { pending, .. } => {
            Action::OrderTriggers((0..pending.len()).collect())
        }
        Decision::ChooseTargets { legal_targets, .. } => Action::ChooseTarget(legal_targets[0]),
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(false),
        Decision::ChooseCostTargets { candidates, .. } => Action::ChooseCostTarget(candidates[0]),
        Decision::ChooseCastMode { options, .. } => Action::ChooseCastMode(options[0]),
        Decision::ChooseKicker { .. } => Action::ChooseKicker(false),
        Decision::ChooseOptionalCost { .. } => {
            Action::ChooseOptionalCost(OptionalCostChoice::Decline)
        }
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.into_iter().take(count as usize).collect())
        }
        other => panic!("unexpected choice: {other:?}"),
    }
}

/// Plays on until `stop` holds at a decision, answering with `answer`, else
/// the first legal answer (passing priority, attacking and blocking with
/// nothing).
fn run_until_v1(
    state: &mut GameState,
    stop: impl Fn(&GameState, &Decision) -> bool,
    answer: impl Fn(&GameState, &Decision) -> Option<Action>,
) {
    for _ in 0..400 {
        let decision = next_v1(state);
        if stop(state, &decision) {
            return;
        }
        let action = answer(state, &decision).unwrap_or_else(|| first_answer_v1(&decision));
        act_v1(state, action);
    }
    panic!("the condition never held");
}

/// Whether the game is idle: a priority decision with nothing on the stack
/// or waiting to go there.
fn idle_v1(state: &GameState, decision: &Decision) -> bool {
    matches!(decision, Decision::CastSpellOrPass { .. })
        && state.stack.is_empty()
        && state.engine.pending_triggers.is_empty()
        && state.engine.pending_effect.is_none()
}

/// Plays on until idle, choosing `object` whenever a target or selection
/// offers it.
fn settle_choosing_v1(state: &mut GameState, object: Option<ObjectId>) {
    run_until_v1(state, idle_v1, |_, decision| {
        let object = object?;
        match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(object)) =>
            {
                Some(Action::ChooseTarget(Target::Object(object)))
            }
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(object)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(object)))
            }
            _ => None,
        }
    });
}

/// Casts `spell` at a priority decision, answering its targets with
/// `targets` in order.
fn cast_v1(state: &mut GameState, spell: ObjectId, targets: &[Target]) {
    assert!(
        matches!(next_v1(state), Decision::CastSpellOrPass { castable_spells, .. }
            if castable_spells.contains(&spell)),
        "{} is not castable",
        state.objects.get(spell).name
    );
    act_v1(state, Action::CastSpell(spell));
    for &target in targets {
        match next_v1(state) {
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target) => {
                act_v1(state, Action::ChooseTarget(target));
            }
            other => panic!("expected the target {target:?}, got {other:?}"),
        }
    }
}

/// ChooseTarget writes the pending cast. Advance to priority to publish
/// Stifle's target on the spell before inspecting it, without passing.
fn cast_stifle_v1(state: &mut GameState, spell: ObjectId, target: crate::ids::StackItemId) {
    cast_v1(state, spell, &[Target::StackItem(target)]);
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
}

/// Activates `source`'s ability `index` at a priority decision, answering
/// its targets with `targets` in order.
fn activate_v1(state: &mut GameState, source: ObjectId, index: u8, targets: &[Target]) {
    assert!(
        matches!(next_v1(state), Decision::CastSpellOrPass { activatable_abilities, .. }
            if activatable_abilities.contains(&(source, index))),
        "{} ability {index} is not activatable",
        state.objects.get(source).name
    );
    act_v1(state, Action::ActivateAbility(source, index));
    for &target in targets {
        match next_v1(state) {
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target) => {
                act_v1(state, Action::ChooseTarget(target));
            }
            other => panic!("expected the target {target:?}, got {other:?}"),
        }
    }
}

/// `actor` reanimates the opponent's Phyrexian Metamorph, which enters as
/// a copy of `donor`; the game then plays on until idle. Returns the
/// Metamorph.
fn reanimate_metamorph_copying_v1(
    state: &mut GameState,
    actor: PlayerId,
    donor: ObjectId,
) -> ObjectId {
    let metamorph = put(
        state,
        actor.opponent(),
        "Phyrexian Metamorph",
        Zone::Graveyard,
    );
    let reanimate = put(state, actor, "Reanimate", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
    cast_v1(state, reanimate, &[Target::Object(metamorph)]);
    run_until_v1(
        state,
        |_, decision| matches!(decision, Decision::ChooseEffectTargets { source, .. } if *source == metamorph),
        |_, _| None,
    );
    act_v1(state, Action::ChooseEffectTarget(Target::Object(donor)));
    settle_choosing_v1(state, None);
    assert_eq!(state.objects.get(metamorph).zone, Zone::Battlefield);
    metamorph
}

/// `actor` casts Dark Ritual and copies it on the stack, and both resolve:
/// a spell copy whose identity only its creation and cessation records name
/// (no target, no receipt). Returns that identity.
fn copied_dark_ritual_v1(state: &mut GameState, actor: PlayerId) -> u64 {
    let ritual = put(state, actor, "Dark Ritual", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
    cast_v1(state, ritual, &[]);
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
    let (_, copy) = engine::copy_spell_for(state, ritual, actor).expect("a copy of Dark Ritual");
    settle_choosing_v1(state, None);
    let records = state
        .engine
        .event_history
        .iter()
        .filter(|event| {
            matches!(event, CommittedEvent::SpellCopyCreatedV1 { stack_item_id, .. }
                | CommittedEvent::SpellCopyCeasedV1 { stack_item_id, .. } if *stack_item_id == copy)
        })
        .count();
    assert_eq!(records, 2, "the copy's creation and cessation");
    copy.0
}

/// `actor` casts Chain Lightning at the opponent, who pays {R}{R} for its
/// copy and aims the copy at `retarget`: a genuine spell copy whose
/// identity its creation, cessation and `Targeted` records name. Returns
/// that identity.
fn chain_lightning_copy_at_v1(state: &mut GameState, actor: PlayerId, retarget: ObjectId) -> u64 {
    let opponent = actor.opponent();
    let chain = put(state, actor, "Chain Lightning", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::R, 1)]);
    add_mana_v1(state, opponent, &[(ManaColor::R, 2)]);
    cast_v1(state, chain, &[Target::Player(opponent)]);
    run_until_v1(state, idle_v1, |_, decision| match decision {
        Decision::ChooseSpellCopyPayment { player, .. } => {
            Some(Action::ChooseSpellCopyPayment(*player == opponent))
        }
        // The paid copy stage: option 1 makes the copy.
        Decision::ChooseEffectOption {
            player,
            option_count: 2,
            ..
        } if *player == opponent => Some(Action::ChooseEffectOption(1)),
        Decision::ChooseSpellCopyRetarget { .. } => Some(Action::ChooseSpellCopyRetarget(true)),
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(retarget)) =>
        {
            Some(Action::ChooseTarget(Target::Object(retarget)))
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(retarget)) =>
        {
            Some(Action::ChooseEffectTarget(Target::Object(retarget)))
        }
        _ => None,
    });
    let copy = state
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::SpellCopyCreatedV1 {
                stack_item_id,
                origin,
                ..
            } if origin.parent == chain => Some(*stack_item_id),
            _ => None,
        })
        .expect("the opponent's copy of Chain Lightning");
    assert!(state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::Targeted { targeting_stack_item, target, .. }
            if *targeting_stack_item == copy && *target == retarget
    )));
    copy.0
}

/// The stack identity of the last cast receipt in the history.
fn last_cast_identity_v1(state: &GameState) -> u64 {
    state
        .engine
        .event_history
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } => Some(receipt.stack_item_id.0),
            _ => None,
        })
        .last()
        .expect("a cast receipt")
}

/// The stack identity a copy-entry provenance record of `kind` (its serde
/// variant name) holds in its `stack_item` field.
fn provenance_identity_v1(state: &GameState, kind: &str) -> u64 {
    let identities: Vec<u64> = state
        .engine
        .event_history
        .iter()
        .filter_map(|event| {
            let value = serde_json::to_value(event).unwrap();
            value["CopyEntryProvenanceV1"]["journal"][kind]["stack_item"].as_u64()
        })
        .collect();
    let [identity] = identities.as_slice() else {
        panic!("one {kind} record, found {identities:?}");
    };
    *identity
}

/// The genuine game `state` (idle, `actor` to act) is rebuilt under B21's
/// seeds 1 to 3 and a full reversal of every stack identity it names, which
/// turns the numeric order of `earlier` (issued first) and `later` around.
/// Each rebuilt game's copy entries pass `validate_retained`, and the
/// rebuilt session offers the live menu. In the fully reversed game, edits
/// of the `kind` record's identity alone are still refused
/// (`assert_identity_edits_refused_v1`).
fn assert_renumbered_copy_entries_hold_v1(
    label: &str,
    actor: PlayerId,
    state: &GameState,
    (earlier, later): (u64, u64),
    kind: &str,
    targeted: bool,
    others: &[(&str, u64)],
) {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    assert!(earlier < later, "{label}: {earlier} {later}");
    validate_retained(state).unwrap_or_else(|error| panic!("{label}: live: {error}"));
    let run = RunV1::new(label.into(), actor, state.clone());
    let ids: Vec<u64> = renumbering_v1(state, 1).1.into_keys().collect();
    assert!(
        ids.contains(&earlier) && ids.contains(&later),
        "{label}: {ids:?}"
    );
    let reversal: std::collections::BTreeMap<u64, u64> =
        ids.iter().copied().zip(ids.iter().rev().copied()).collect();
    for (seed, full_reversal) in [(1, false), (2, false), (3, false), (1, true)] {
        let (objects, mut stack_items) = renumbering_v1(state, seed);
        if full_reversal {
            stack_items = reversal.clone();
            assert!(stack_items[&later] < stack_items[&earlier], "{label}");
        }
        let label = format!("{label}, seed {seed}, full reversal {full_reversal}");
        let renumbered = relabeled_state_v1(state, &objects, &stack_items);
        validate_retained(&renumbered).unwrap_or_else(|error| panic!("{label}: {error}"));
        if full_reversal {
            let others: Vec<(&str, u64)> = others
                .iter()
                .map(|&(what, id)| (what, stack_items[&id]))
                .collect();
            assert_identity_edits_refused_v1(&label, &renumbered, kind, targeted, &others);
        }
        let rebuilt = relabeled_session_v1(&run.session, &objects, &stack_items);
        let menu = rebuilt
            .diagnostic_current_action_semantics()
            .unwrap_or_else(|| panic!("{label}: {:?}", rebuilt.current_response()));
        assert_eq!(
            menu_rows_v1(&menu, None),
            menu_rows_v1(&run.menu(), Some(&objects)),
            "{label}"
        );
    }
}

/// `state` with the `stack_item` of its one `kind` provenance record set to
/// `id`.
fn with_provenance_identity_v1(state: &GameState, kind: &str, id: u64) -> GameState {
    let mut altered = state.clone();
    let history = &mut altered.engine.event_history;
    let at = (0..history.len())
        .find(|&at| {
            serde_json::to_value(history.get(at).unwrap()).unwrap()["CopyEntryProvenanceV1"]
                ["journal"][kind]
                .is_object()
        })
        .expect("the provenance record");
    let mut record = serde_json::to_value(history.remove(at)).unwrap();
    record["CopyEntryProvenanceV1"]["journal"][kind]["stack_item"] = id.into();
    history
        .insert(at, serde_json::from_value(record).unwrap())
        .unwrap();
    altered
}

/// Edits of the `kind` record's identity alone are refused: to a cast's
/// identity (it collides with the cast's receipt), to one past the
/// allocator, and to each of `others` (identities other records own, such
/// as a spell copy's). Where the record's `Targeted` records bind its
/// identity (`targeted`), so is a move to an issued identity no record
/// names.
fn assert_identity_edits_refused_v1(
    label: &str,
    state: &GameState,
    kind: &str,
    targeted: bool,
    others: &[(&str, u64)],
) {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let beyond = state.engine.next_stack_item_id + 1;
    let mut edits = vec![
        (
            "a cast's identity",
            with_provenance_identity_v1(state, kind, last_cast_identity_v1(state)),
        ),
        (
            "an identity past the allocator",
            with_provenance_identity_v1(state, kind, beyond),
        ),
    ];
    if targeted {
        let mut unnamed = with_provenance_identity_v1(state, kind, beyond);
        unnamed.engine.next_stack_item_id = beyond;
        edits.push(("an issued identity no record names", unnamed));
    }
    for &(what, id) in others {
        edits.push((what, with_provenance_identity_v1(state, kind, id)));
    }
    for (edit, altered) in edits {
        assert!(
            validate_retained(&altered).is_err(),
            "{label}: {kind} moved to {edit}"
        );
    }
}

/// The rows of `menu` as sorted JSON text, each arena id renumbered through
/// `objects` (old to new) when given: a renumbered game offers the same
/// rows, naming its renumbered objects, in the order of their new ids.
fn menu_rows_v1(menu: &[ActionSemanticV1], objects: Option<&[u32]>) -> Vec<String> {
    fn renumber(value: &mut serde_json::Value, objects: &[u32]) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, field) in map.iter_mut() {
                    match field.as_u64() {
                        Some(id) if key == "arena_id" => *field = objects[id as usize].into(),
                        _ => renumber(field, objects),
                    }
                }
            }
            serde_json::Value::Array(items) => {
                items.iter_mut().for_each(|item| renumber(item, objects))
            }
            _ => {}
        }
    }
    let mut rows: Vec<String> = menu
        .iter()
        .map(|row| {
            let mut value = serde_json::to_value(row).unwrap();
            if let Some(objects) = objects {
                renumber(&mut value, objects);
            }
            value.to_string()
        })
        .collect();
    rows.sort();
    rows
}

/// Saheeli, Sublime Artificer is cast (a cast before her activation), then
/// her -2 makes Mind Stone a copy of Llanowar Elves; a reanimated
/// Phyrexian Metamorph (a cast after it) copies Mind Stone in the same turn.
/// `validate_saheeli_provenance` places the activation by its `Targeted`
/// records.
#[test]
fn flat_v9_rebuild_keeps_a_renumbered_saheeli_copy_entry() {
    let actor = PlayerId::P0;
    let mut state = ready_v1(actor);
    let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    let host = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
    let model = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
    );
    cast_v1(&mut state, saheeli, &[]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(state.objects.get(saheeli).zone, Zone::Battlefield);
    activate_v1(
        &mut state,
        saheeli,
        0,
        &[Target::Object(host), Target::Object(model)],
    );
    settle_choosing_v1(&mut state, None);
    let elves = state.objects.get(model).card_def;
    assert_eq!(state.objects.get(host).card_def, elves);
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, host);
    assert_eq!(state.objects.get(metamorph).card_def, elves);
    // A later targeted spell copy (review of PR #1173 at 8e79bfd27): the
    // opponent's copy of Chain Lightning, aimed at another of the actor's
    // creatures.
    let victim = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let chain_copy = chain_lightning_copy_at_v1(&mut state, actor, victim);
    let activation = provenance_identity_v1(&state, "SaheeliApplied");
    assert_renumbered_copy_entries_hold_v1(
        "saheeli-copy-entry-renumbering",
        actor,
        &state,
        (activation, last_cast_identity_v1(&state)),
        "SaheeliApplied",
        true,
        &[("a later targeted spell copy's identity", chain_copy)],
    );
}

/// The actor Bolts the opponent (a cast before the trigger), whose Absorbing
/// Man then becomes a copy of the actor's Mind Stone at its precombat main
/// phase. On the actor's next turn a reanimated Phyrexian Metamorph (a cast
/// after the trigger resolved) copies Absorbing Man.
/// `validate_absorbing_provenance` places the trigger by its `Targeted`
/// records and its own record.
#[test]
fn flat_v9_rebuild_keeps_a_renumbered_absorbing_man_copy_entry() {
    let actor = PlayerId::P0;
    let other = actor.opponent();
    let mut state = ready_v1(actor);
    let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
    let donor = put(&mut state, other, "Absorbing Man", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    cast_v1(&mut state, bolt, &[Target::Player(other)]);
    settle_choosing_v1(&mut state, None);
    let turn = state.turn;
    let stone_def = state.objects.get(stone).card_def;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == other
                && idle_v1(state, decision)
                && state.objects.get(donor).card_def == stone_def
        },
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(stone)) =>
            {
                Some(Action::ChooseTarget(Target::Object(stone)))
            }
            _ => None,
        },
    );
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    assert_eq!(state.objects.get(donor).card_def, stone_def);
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, donor);
    assert_eq!(engine::effective_name(&state, metamorph), "Absorbing Man");
    let trigger = provenance_identity_v1(&state, "AbsorbingCopyApplied");
    assert_renumbered_copy_entries_hold_v1(
        "absorbing-man-copy-entry-renumbering",
        actor,
        &state,
        (trigger, last_cast_identity_v1(&state)),
        "AbsorbingCopyApplied",
        true,
        &[],
    );
}

/// Wrath of God destroys the actor's Vaultborn Tyrant, whose death trigger
/// makes an artifact token copy of it; a reanimated Phyrexian Metamorph (a
/// cast after the trigger) copies the token. `authenticated_mods_for_link`
/// places the producer by the token's creation window and the record's
/// place. A copy of Dark Ritual made earlier owns an identity only its
/// creation and cessation records name; the record moved onto it is refused
/// (review of PR #1173, finding 2).
#[test]
fn flat_v9_rebuild_keeps_a_renumbered_vaultborn_token_copy_entry() {
    let actor = PlayerId::P0;
    let mut state = ready_v1(actor);
    let ritual_copy = copied_dark_ritual_v1(&mut state, actor);
    let tyrant = put(&mut state, actor, "Vaultborn Tyrant", Zone::Battlefield);
    let wrath = put(&mut state, actor, "Wrath of God", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::W, 2), (ManaColor::C, 2)]);
    cast_v1(&mut state, wrath, &[]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(state.objects.get(tyrant).zone, Zone::Graveyard);
    let tyrant_def = state.objects.get(tyrant).card_def;
    let token = state.players[actor.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| {
            state.objects.get(object).v4.is_token
                && state.objects.get(object).card_def == tyrant_def
        })
        .expect("Vaultborn Tyrant's artifact token copy");
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, token);
    assert_eq!(state.objects.get(metamorph).card_def, tyrant_def);
    let later_copy = copied_dark_ritual_v1(&mut state, actor);
    let trigger = provenance_identity_v1(&state, "TokenCopyCreated");
    assert_renumbered_copy_entries_hold_v1(
        "vaultborn-token-copy-entry-renumbering",
        actor,
        &state,
        (trigger, last_cast_identity_v1(&state)),
        "TokenCopyCreated",
        false,
        &[
            ("a spell copy's identity", ritual_copy),
            ("a later spell copy's identity", later_copy),
        ],
    );
}

/// The actor Bolts the opponent and, holding priority, animates Creeping Tar
/// Pit above the Bolt (a cast before the animation, still on the stack when
/// it resolves). After the Bolt resolves, a reanimated Phyrexian Metamorph
/// (a cast after the animation) copies the animated land.
/// `donor_land_animated_at_entry` binds the animation by its record's place,
/// timestamp and turn. The record moved onto an earlier Dark Ritual copy's
/// identity is refused (review of PR #1173, finding 2).
#[test]
fn flat_v9_rebuild_keeps_a_renumbered_land_animation_copy_entry() {
    let actor = PlayerId::P0;
    let mut state = ready_v1(actor);
    let ritual_copy = copied_dark_ritual_v1(&mut state, actor);
    let land = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(
        &mut state,
        actor,
        &[
            (ManaColor::R, 1),
            (ManaColor::U, 1),
            (ManaColor::B, 1),
            (ManaColor::C, 1),
        ],
    );
    cast_v1(&mut state, bolt, &[Target::Player(actor.opponent())]);
    // The cast completes, and publishes its receipt, before priority.
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let bolt_cast = last_cast_identity_v1(&state);
    activate_v1(&mut state, land, 0, &[]);
    // The animation is paid and published above the Bolt.
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(state.stack.len(), 2);
    settle_choosing_v1(&mut state, None);
    assert!(engine::object_has_type(
        &state,
        land,
        crate::card_def::CardType::Creature
    ));
    let animation = provenance_identity_v1(&state, "LandAnimated");
    assert!(bolt_cast < animation);
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, land);
    assert_eq!(
        state.objects.get(metamorph).card_def,
        state.objects.get(land).card_def
    );
    // Highway Robbery reaches its resolution-time cost offer, declined, and
    // finishes; then a later copy of Dark Ritual (review of PR #1173 at
    // 8e79bfd27, finding 3 and the controls).
    let robbery = put(&mut state, actor, "Highway Robbery", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1), (ManaColor::C, 1)]);
    cast_v1(&mut state, robbery, &[]);
    settle_choosing_v1(&mut state, None);
    let offered_at = (0..state.engine.event_history.len())
        .find(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::SpellResolutionOptionalCostOfferedV1 { .. })
            )
        })
        .expect("Highway Robbery's archived offer");
    let later_copy = copied_dark_ritual_v1(&mut state, actor);
    let mut archived = state.clone();
    let history = &mut archived.engine.event_history;
    let mut offer = serde_json::to_value(history.remove(offered_at)).unwrap();
    offer["SpellResolutionOptionalCostOfferedV1"]["item"]["v4"]["stack_item_id"] =
        provenance_identity_v1(&state, "LandAnimated").into();
    history
        .insert(offered_at, serde_json::from_value(offer).unwrap())
        .unwrap();
    assert!(
        crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained(&archived).is_err(),
        "the archived offer's row claims the animation's identity"
    );
    assert_renumbered_copy_entries_hold_v1(
        "land-animation-copy-entry-renumbering",
        actor,
        &state,
        (bolt_cast, animation),
        "LandAnimated",
        false,
        &[
            ("a spell copy's identity", ritual_copy),
            ("a later spell copy's identity", later_copy),
        ],
    );
    assert_renumbered_copy_entries_hold_v1(
        "land-animation-copy-entry-renumbering-after",
        actor,
        &state,
        (animation, last_cast_identity_v1(&state)),
        "LandAnimated",
        false,
        &[
            ("a spell copy's identity", ritual_copy),
            ("a later spell copy's identity", later_copy),
        ],
    );
}

/// Review of PR #1173, finding 1: a Prepare copy, cast from exile, leaves
/// the stack with no move of its card, so Saheeli's sorcery-speed check
/// finds its departure by its cast identity (`PrepareCopyCeasedV1`).
/// Carnivorous Cultivator enters prepared and its Enroot copy is cast and
/// resolves; then Saheeli is cast, her -2 makes Mind Stone a copy of
/// Llanowar Elves, and a reanimated Phyrexian Metamorph copies Mind Stone.
/// The copy entry holds live and under B21. Enroot's departure naming
/// another cast's identity, or recorded only after the activation, is
/// refused, as an Enroot still on the stack was.
///
/// Finding 2's live owners, on the same game: the activation's identity held
/// by an activation being announced, or by another object's resolving item,
/// is refused; held by Saheeli's own resolving ability, it is accepted.
#[test]
fn flat_v9_rebuild_keeps_a_saheeli_copy_entry_after_a_prepare_cast() {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let actor = PlayerId::P0;
    let mut state = ready_v1(actor);
    let cultivator = put(&mut state, actor, "Carnivorous Cultivator", Zone::Hand);
    let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    let host = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
    let model = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    cast_v1(&mut state, cultivator, &[]);
    settle_choosing_v1(&mut state, None);
    let enroot = state
        .exile
        .iter()
        .copied()
        .find(|&id| state.objects.get(id).name == "Enroot")
        .expect("Carnivorous Cultivator enters prepared");
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1)]);
    cast_v1(&mut state, enroot, &[]);
    // Enroot searches for a land; its resolution waits on the choice.
    let resolving = std::cell::RefCell::new(None);
    run_until_v1(
        &mut state,
        |state, decision| {
            idle_v1(state, decision)
                && state
                    .engine
                    .event_history
                    .iter()
                    .any(|event| matches!(event, CommittedEvent::PrepareCopyCeasedV1 { .. }))
        },
        |state, decision| match decision {
            Decision::ChooseEffectTargets {
                legal_targets,
                selected_count: 0,
                ..
            } => {
                let mut held = resolving.borrow_mut();
                if held.is_none() {
                    *held = state.engine.pending_effect.clone();
                }
                Some(Action::ChooseEffectTarget(legal_targets[0]))
            }
            _ => None,
        },
    );
    let continuation = resolving
        .into_inner()
        .expect("Enroot's resolution waited on its search");
    assert_eq!(continuation.resolving_item.source, enroot);
    let enroot_cast = state
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == enroot => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("Enroot's cast receipt");
    let ceased_at = (0..state.engine.event_history.len())
        .find(|&at| {
            matches!(state.engine.event_history.get(at),
                Some(CommittedEvent::PrepareCopyCeasedV1 { stack_item_id }) if *stack_item_id == enroot_cast)
        })
        .expect("Enroot ceased by its cast identity");
    assert!(!state.engine.event_history.iter().any(|event| matches!(
        event,
        CommittedEvent::ZoneChange { object, from: Zone::Stack, .. } if *object == enroot
    )));

    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
    );
    cast_v1(&mut state, saheeli, &[]);
    settle_choosing_v1(&mut state, None);
    activate_v1(
        &mut state,
        saheeli,
        0,
        &[Target::Object(host), Target::Object(model)],
    );
    settle_choosing_v1(&mut state, None);
    let elves = state.objects.get(model).card_def;
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, host);
    assert_eq!(state.objects.get(metamorph).card_def, elves);
    let activation = provenance_identity_v1(&state, "SaheeliApplied");
    assert_renumbered_copy_entries_hold_v1(
        "saheeli-copy-entry-after-prepare-renumbering",
        actor,
        &state,
        (activation, last_cast_identity_v1(&state)),
        "SaheeliApplied",
        true,
        &[("the Prepare cast's identity", enroot_cast.0)],
    );

    // Wrong or unrelated departures of the Enroot cast.
    let cultivator_cast = state
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == cultivator => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("Carnivorous Cultivator's cast receipt");
    let renamed = |state: &GameState| {
        let mut altered = state.clone();
        let history = &mut altered.engine.event_history;
        history.remove(ceased_at);
        history
            .insert(
                ceased_at,
                CommittedEvent::PrepareCopyCeasedV1 {
                    stack_item_id: cultivator_cast,
                },
            )
            .unwrap();
        altered
    };
    let another = renamed(&state);
    assert!(
        validate_retained(&another).is_err(),
        "Enroot's departure names another cast"
    );
    let mut late = renamed(&state);
    late.engine
        .event_history
        .push(CommittedEvent::PrepareCopyCeasedV1 {
            stack_item_id: enroot_cast,
        })
        .unwrap();
    assert!(
        validate_retained(&late).is_err(),
        "Enroot departs only after the activation"
    );

    // Live owners of the activation's identity.
    let activation = crate::ids::StackItemId(activation);
    let mut announced = state.clone();
    let mut row = continuation.resolving_item.clone();
    row.v4.stack_item_id = activation;
    announced.engine.spellbench_neutral_v1.pending_activation = Some(row);
    assert!(
        validate_retained(&announced).is_err(),
        "an announcement holds the activation's identity"
    );
    let mut resolving_other = state.clone();
    let mut other = continuation.clone();
    other.resolving_item.v4.stack_item_id = activation;
    resolving_other.engine.pending_effect = Some(other.clone());
    assert!(
        validate_retained(&resolving_other).is_err(),
        "another object's resolving item holds the activation's identity"
    );
    let mut resolving_own = state.clone();
    let mut own = other;
    own.resolving_item.source = saheeli;
    own.resolving_item.kind = crate::state::StackItemKind::ActivatedAbility;
    resolving_own.engine.pending_effect = Some(own);
    validate_retained(&resolving_own)
        .unwrap_or_else(|error| panic!("Saheeli's own resolving ability: {error}"));
}

/// `state` with one field of the `TokenCopyCreated` record of `token` set
/// to `value`.
fn with_token_record_field_v1(
    state: &GameState,
    token: ObjectId,
    field: &str,
    value: serde_json::Value,
) -> GameState {
    let mut altered = state.clone();
    let history = &mut altered.engine.event_history;
    let at = (0..history.len())
        .find(|&at| {
            serde_json::to_value(history.get(at).unwrap()).unwrap()["CopyEntryProvenanceV1"]
                ["journal"]["TokenCopyCreated"]["token"]["object"]
                .as_u64()
                == Some(u64::from(token.0))
        })
        .expect("the token's creation record");
    let mut record = serde_json::to_value(history.remove(at)).unwrap();
    record["CopyEntryProvenanceV1"]["journal"]["TokenCopyCreated"][field] = value;
    history
        .insert(at, serde_json::from_value(record).unwrap())
        .unwrap();
    altered
}

/// The token copies of `card_def` on `actor`'s battlefield, in arena order.
fn token_copies_v1(state: &GameState, actor: PlayerId, card_def: u16) -> Vec<ObjectId> {
    state.players[actor.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| {
            let live = state.objects.get(object);
            live.v4.is_token && live.card_def == card_def
        })
        .collect()
}

/// `actor` plays a Forest and pays for Springheart Nantuko's landfall copy;
/// the game then plays on until idle. With `second_elspeth`, a constructed
/// board outside the signed pool (ruling 587 on PR #1173 at 873dfc8af): a
/// second Elspeth, Storm Slayer is put onto `actor`'s battlefield while the
/// landfall trigger waits for the opponent's last pass, so the trigger
/// resolves under two Elspeths and makes four copies; the legend rule then
/// keeps one Elspeth.
fn springheart_landfall_v1(state: &mut GameState, actor: PlayerId, second_elspeth: bool) {
    let forest = put(state, actor, "Forest", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
    act_v1(state, Action::PlayLand(forest));
    if second_elspeth {
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player != actor)
                    && !state.stack.is_empty()
            },
            |_, _| None,
        );
        let elspeth = put(state, actor, "Elspeth, Storm Slayer", Zone::Battlefield);
        crate::planeswalker_v1::add_loyalty_counters(state, elspeth, 5);
    }
    run_until_v1(state, idle_v1, |_, decision| match decision {
        Decision::ChooseLegendPermanent { candidates, .. } => {
            Some(Action::ChooseLegendPermanent(candidates[0]))
        }
        _ => None,
    });
}

/// Elspeth, Storm Slayer doubles Springheart Nantuko's landfall copy of the
/// Llanowar Elves it enchants, so the sibling tokens share the trigger's
/// identity in one creation batch, and a reanimated Phyrexian Metamorph
/// copies the token of the batch's receipt number `copied` (in history
/// order). The genuine doubled game makes two siblings; with
/// `second_elspeth`, the constructed board of `springheart_landfall_v1`
/// makes four. Returns the game, the batch's receipts (history position,
/// token, creation position) in history order, and the Elves' definition.
fn springheart_batch_v1(
    actor: PlayerId,
    copied: usize,
    second_elspeth: bool,
) -> (GameState, Vec<(usize, ObjectId, usize)>, u16) {
    let mut state = ready_v1(actor);
    let host = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let elspeth = put(
        &mut state,
        actor,
        "Elspeth, Storm Slayer",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, elspeth, 5);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(host));
    assert_eq!(state.objects.get(nantuko).zone, Zone::Battlefield);
    let elves = state.objects.get(host).card_def;
    springheart_landfall_v1(&mut state, actor, second_elspeth);
    let receipts = token_receipts_v1(&state);
    let size = if second_elspeth { 4 } else { 2 };
    assert_eq!(
        receipts.len(),
        size,
        "Elspeth doubles the copy: {receipts:?}"
    );
    assert!(
        receipts
            .windows(2)
            .all(|pair| pair[0].2 < pair[1].2 && pair[0].0 + 1 == pair[1].0)
            && receipts[size - 1].2 < receipts[0].0,
        "adjacent receipts follow the creations, which all precede them: {receipts:?}"
    );
    assert_eq!(
        token_copies_v1(&state, actor, elves).len(),
        size,
        "{receipts:?}"
    );
    let trigger = provenance_identities_v1(&state, "TokenCopyCreated");
    assert!(
        trigger.len() == size && trigger.iter().all(|&id| id == trigger[0]),
        "{trigger:?}"
    );
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, receipts[copied].1);
    assert_eq!(state.objects.get(metamorph).card_def, elves);
    (state, receipts, elves)
}

/// Every `TokenCopyCreated` record: (history position, token, creation
/// position), in history order.
fn token_receipts_v1(state: &GameState) -> Vec<(usize, ObjectId, usize)> {
    state
        .engine
        .event_history
        .iter()
        .enumerate()
        .filter_map(|(at, event)| {
            let value = serde_json::to_value(event).unwrap();
            let record = &value["CopyEntryProvenanceV1"]["journal"]["TokenCopyCreated"];
            Some((
                at,
                ObjectId(u32::try_from(record["token"]["object"].as_u64()?).unwrap()),
                usize::try_from(record["create_at"].as_u64()?).unwrap(),
            ))
        })
        .collect()
}

/// `state` with the history rows at `a` and `b` exchanged, their contents
/// unchanged.
fn with_rows_exchanged_v1(state: &GameState, a: usize, b: usize) -> GameState {
    let mut altered = state.clone();
    let history = &mut altered.engine.event_history;
    let (low, high) = (a.min(b), a.max(b));
    let upper = history.remove(high);
    let lower = history.remove(low);
    history.insert(low, upper).unwrap();
    history.insert(high, lower).unwrap();
    altered
}

/// Records `validate_retained`'s verdict on `state` against `refuse`,
/// printing it, so a run on earlier code shows every check's result even
/// after a wrong one (ruling 587 on PR #1173 at 873dfc8af).
fn verdict_v1(wrong: &mut Vec<String>, label: &str, state: &GameState, refuse: bool) {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let outcome = match validate_retained(state) {
        Ok(()) => "held".to_string(),
        Err(error) => format!("refused ({error})"),
    };
    let right = outcome.starts_with("refused") == refuse;
    let expected = if refuse { "refused" } else { "held" };
    let line = format!(
        "{} {label}: expected {expected}, {outcome}",
        if right { "ok" } else { "WRONG" }
    );
    println!("{line}");
    if !right {
        wrong.push(line);
    }
}

/// Records whether `check` (the B21 rebuild assertions) held, printing it,
/// without stopping the test at a failure.
fn b21_verdict_v1(wrong: &mut Vec<String>, label: &str, check: impl FnOnce()) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check));
    let line = match outcome {
        Ok(()) => format!("ok {label}: B21 holds"),
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_default();
            format!("WRONG {label}: B21 failed: {message}")
        }
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
}

/// Reviews of PR #1173 at 8e79bfd27 (finding 1) and 873dfc8af (rulings 575
/// and 587). In the genuine doubled Springheart game, with either sibling
/// copied by the Metamorph, the game holds live and under B21. On the one
/// batch, each edit of the uncopied sibling's record alone is refused: its
/// creation index moved to an unrelated earlier event, the two receipt rows
/// exchanged, its identity split from the batch's (also refused by
/// Springheart's trigger conservation: one trigger, two identities), and
/// an unrelated row moved between the two receipts. On the constructed
/// four-copy board, with the first or the last sibling copied, the game
/// holds live and under B21, and each exchange of two other receipts is
/// refused, adjacent or not. A turn later a second landfall makes two more
/// copies with the same producer and donor; the first token's record moved
/// onto the second trigger's identity is refused, so is the uncopied
/// first-batch sibling's record moved there (a split the conservation
/// count allows), and so is a maximal saved creation index, without an
/// overflow. Every check runs and prints its verdict; the test fails at the
/// end on any wrong one.
#[test]
fn flat_v9_springheart_token_copies_share_an_identity_only_within_one_batch() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    for copied in [0, 1] {
        let (state, receipts, _) = springheart_batch_v1(actor, copied, false);
        let label = format!("springheart-doubled-siblings-copied-{copied}");
        let trigger = provenance_identities_v1(&state, "TokenCopyCreated")[0];
        verdict_v1(&mut wrong, &format!("{label}: genuine"), &state, false);
        b21_verdict_v1(&mut wrong, &label, || {
            assert_renumbered_copy_entries_hold_v1(
                &label,
                actor,
                &state,
                (trigger, last_cast_identity_v1(&state)),
                "TokenCopyCreated",
                false,
                &[],
            );
        });
        let (_, other_token, _) = receipts[1 - copied];
        let unrelated = (0..receipts[0].0)
            .find(|&at| {
                matches!(
                    state.engine.event_history.get(at),
                    Some(CommittedEvent::PublishedCastIdentityV1 { .. })
                )
            })
            .expect("Springheart Nantuko's cast receipt, earlier and unrelated");
        verdict_v1(
            &mut wrong,
            &format!("{label}: the uncopied sibling's creation index moved to an unrelated event"),
            &with_token_record_field_v1(&state, other_token, "create_at", unrelated.into()),
            true,
        );
        verdict_v1(
            &mut wrong,
            &format!("{label}: the two receipt rows exchanged"),
            &with_rows_exchanged_v1(&state, receipts[0].0, receipts[1].0),
            true,
        );
        let beyond = state.engine.next_stack_item_id + 1;
        let mut split =
            with_token_record_field_v1(&state, other_token, "stack_item", beyond.into());
        split.engine.next_stack_item_id = beyond;
        verdict_v1(
            &mut wrong,
            &format!("{label}: the uncopied sibling's identity split from the batch's"),
            &split,
            true,
        );
        if copied == 0 {
            // The uncopied sibling's receipt exchanged with the unrelated
            // row after it, which then lies between the two receipts.
            let after = receipts[1].0 + 1;
            let row = serde_json::to_value(state.engine.event_history.get(after).unwrap()).unwrap();
            let kind = row
                .as_object()
                .and_then(|object| object.keys().next().cloned())
                .or_else(|| row.as_str().map(str::to_string))
                .unwrap_or_default();
            verdict_v1(
                &mut wrong,
                &format!("{label}: an unrelated row ({kind}) moved between the two receipts"),
                &with_rows_exchanged_v1(&state, receipts[1].0, after),
                true,
            );
        }
    }

    for copied in [0, 3] {
        let (state, receipts, _) = springheart_batch_v1(actor, copied, true);
        let label = format!("springheart-constructed-four-siblings-copied-{copied}");
        let trigger = provenance_identities_v1(&state, "TokenCopyCreated")[0];
        verdict_v1(&mut wrong, &format!("{label}: genuine"), &state, false);
        b21_verdict_v1(&mut wrong, &label, || {
            assert_renumbered_copy_entries_hold_v1(
                &label,
                actor,
                &state,
                (trigger, last_cast_identity_v1(&state)),
                "TokenCopyCreated",
                false,
                &[],
            );
        });
        let others: Vec<usize> = (0..4).filter(|&k| k != copied).collect();
        for (i, &a) in others.iter().enumerate() {
            for &b in &others[i + 1..] {
                verdict_v1(
                    &mut wrong,
                    &format!("{label}: receipts {a} and {b} exchanged"),
                    &with_rows_exchanged_v1(&state, receipts[a].0, receipts[b].0),
                    true,
                );
            }
        }
    }

    let (mut state, receipts, _) = springheart_batch_v1(actor, 0, false);
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    springheart_landfall_v1(&mut state, actor, false);
    let triggers = provenance_identities_v1(&state, "TokenCopyCreated");
    let [first, _, second, _] = triggers.as_slice() else {
        panic!("two doubled batches: {triggers:?}");
    };
    assert_ne!(first, second);
    verdict_v1(&mut wrong, "second landfall: genuine", &state, false);
    let copied = receipts[0].1;
    verdict_v1(
        &mut wrong,
        "second landfall: the first token's record moved onto the second trigger's identity",
        &with_token_record_field_v1(&state, copied, "stack_item", (*second).into()),
        true,
    );
    // Two landfall triggers and two copy identities: Springheart's trigger
    // conservation still balances, so only the batch rule can refuse this.
    verdict_v1(
        &mut wrong,
        "second landfall: the uncopied first-batch sibling moved onto the second trigger's identity",
        &with_token_record_field_v1(&state, receipts[1].1, "stack_item", (*second).into()),
        true,
    );
    verdict_v1(
        &mut wrong,
        "second landfall: a maximal saved creation index",
        &with_token_record_field_v1(&state, copied, "create_at", u64::MAX.into()),
        true,
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// `actor` casts Springheart Nantuko as a creature (not bestowed) and plays
/// a Forest: the landfall trigger, with Nantuko attached to nothing, makes
/// a Green Insect token that no receipt names. Returns the game, Nantuko,
/// the Insect and the Insect's definition.
fn springheart_insect_v1(actor: PlayerId) -> (GameState, ObjectId, ObjectId, u16) {
    let mut state = ready_v1(actor);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    // No creature is on the battlefield, so Bestow has no legal target: the
    // engine issues no mode choice and casts Nantuko as a creature.
    let cast = next_v1(&mut state);
    assert!(
        !matches!(cast, Decision::ChooseSpellMode { .. }),
        "no Bestow target, no mode choice: {cast:?}"
    );
    settle_choosing_v1(&mut state, None);
    assert_eq!(state.objects.get(nantuko).zone, Zone::Battlefield);
    assert!(state.objects.get(nantuko).v4.attached_to.is_none());
    springheart_landfall_v1(&mut state, actor, false);
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let insects = token_copies_v1(&state, actor, insect_def);
    let [insect] = insects.as_slice() else {
        panic!("one Green Insect: {insects:?}");
    };
    assert!(
        token_receipts_v1(&state).is_empty(),
        "no receipt names the Insect"
    );
    (state, nantuko, *insect, insect_def)
}

/// Plays on to `actor`'s next main phase and makes a second Springheart
/// landfall there. Returns every token-copy identity, in history order.
fn next_turn_landfall_v1(state: &mut GameState, actor: PlayerId) -> Vec<u64> {
    let turn = state.turn;
    run_until_v1(
        state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    springheart_landfall_v1(state, actor, false);
    provenance_identities_v1(state, "TokenCopyCreated")
}

/// Review of PR #1173 at 12afcb5ff (findings 1 and 2). In the genuine
/// doubled Springheart game, with either sibling copied by the Metamorph,
/// the copied token's own receipt moved to generation 1 is refused: the
/// writer records every token at generation 0, so such a receipt contradicts
/// the token instead of leaving it receipt-free. After a second landfall a
/// turn later, the uncopied first-batch sibling's record moved onto the
/// second trigger's identity, with its receipt also exchanged with the
/// unrelated row after it, is refused: its creation still precedes the
/// copied receipt, which no separate resolution allows. An ordinary
/// receipt-free token (an unattached Springheart's Green Insect) copied by
/// the Metamorph holds. Every check runs and prints its verdict; the test
/// fails at the end on any wrong one.
#[test]
fn flat_v9_springheart_token_receipts_bind_generation_and_chronology() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    for copied in [0, 1] {
        let (state, receipts, _) = springheart_batch_v1(actor, copied, false);
        let label = format!("springheart-doubled-siblings-copied-{copied}");
        verdict_v1(&mut wrong, &format!("{label}: genuine"), &state, false);
        let token = receipts[copied].1;
        verdict_v1(
            &mut wrong,
            &format!("{label}: the copied token's own receipt at generation 1"),
            &with_token_record_field_v1(
                &state,
                token,
                "token",
                serde_json::json!({"object": token.0, "zone_change_count": 1}),
            ),
            true,
        );
    }

    let (mut state, receipts, _) = springheart_batch_v1(actor, 0, false);
    let triggers = next_turn_landfall_v1(&mut state, actor);
    let [first, _, second, _] = triggers.as_slice() else {
        panic!("two doubled batches: {triggers:?}");
    };
    assert_ne!(first, second);
    verdict_v1(&mut wrong, "second landfall: genuine", &state, false);
    let split = with_token_record_field_v1(&state, receipts[1].1, "stack_item", (*second).into());
    let after = receipts[1].0 + 1;
    let row = serde_json::to_value(split.engine.event_history.get(after).unwrap()).unwrap();
    let kind = row
        .as_object()
        .and_then(|object| object.keys().next().cloned())
        .or_else(|| row.as_str().map(str::to_string))
        .unwrap_or_default();
    verdict_v1(
        &mut wrong,
        &format!(
            "second landfall: the uncopied first-batch sibling moved onto the second trigger's identity and exchanged with the unrelated row ({kind}) after it"
        ),
        &with_rows_exchanged_v1(&split, receipts[1].0, after),
        true,
    );

    let (mut state, _, insect, insect_def) = springheart_insect_v1(actor);
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, insect);
    assert_eq!(state.objects.get(metamorph).card_def, insect_def);
    verdict_v1(
        &mut wrong,
        "an ordinary receipt-free Green Insect copied by the Metamorph",
        &state,
        false,
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Review of PR #1173 at 12afcb5ff (legal-play objection, ruled class (a)).
/// One Springheart Nantuko, cast as a creature, makes a Green Insect at its
/// first landfall; Aether Spellbomb returns it to hand; it is bestowed on
/// that Insect; at the next landfall a turn later its controller pays, and
/// the copy of the enchanted Insect is itself a Green Insect token, with a
/// paid-copy receipt. A reanimated Phyrexian Metamorph copies that token,
/// and the game must hold. Springheart's trigger conservation counts each
/// trigger's outcome once: a paid copy through its receipt's identity, a
/// declined payment through its fallback Green Insect. The creation of an
/// authenticated paid copy is not also a fallback Insect
/// (`copy_entry_v1::springheart_paid_insects_v1`), so two landfalls show two
/// outcomes. Before that rule (through 4ff2e059d, and at f540c0af3) the
/// paid copy's creation was counted twice, and the game halted when the
/// Metamorph entered.
#[test]
fn flat_v9_springheart_paid_copy_of_its_own_insect_holds() {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let actor = PlayerId::P0;
    let (mut state, nantuko, insect, insect_def) = springheart_insect_v1(actor);
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(state.objects.get(nantuko).zone, Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(insect));
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(insect),
        "bestowed on the Insect"
    );
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, copy, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    assert_eq!(
        state.objects.get(*copy).card_def,
        insect_def,
        "the paid copy is itself a Green Insect token"
    );
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, *copy);
    assert_eq!(state.objects.get(metamorph).card_def, insect_def);
    validate_retained(&state).unwrap_or_else(|error| panic!("genuine: {error}"));
}

/// The genuine Green Insect board: `actor` casts Springheart Nantuko as a
/// creature and plays a Forest, so the unattached Nantuko's landfall makes
/// its fallback Green Insect (two from one creation, under `elspeth`'s
/// Elspeth, Storm Slayer; their history positions are printed); Aether
/// Spellbomb returns Nantuko to hand, and it is bestowed on the first
/// Insect. Returns the game, the fallback Insects and the Green Insect
/// token's definition.
fn springheart_on_its_insect_v1(actor: PlayerId, elspeth: bool) -> (GameState, Vec<ObjectId>, u16) {
    let mut state = ready_v1(actor);
    if elspeth {
        let walker = put(
            &mut state,
            actor,
            "Elspeth, Storm Slayer",
            Zone::Battlefield,
        );
        crate::planeswalker_v1::add_loyalty_counters(&mut state, walker, 5);
    }
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    // No creature is on the battlefield, so Bestow has no legal target: the
    // engine issues no mode choice and casts Nantuko as a creature.
    let cast = next_v1(&mut state);
    assert!(
        !matches!(cast, Decision::ChooseSpellMode { .. }),
        "no Bestow target, no mode choice: {cast:?}"
    );
    settle_choosing_v1(&mut state, None);
    assert!(state.objects.get(nantuko).v4.attached_to.is_none());
    springheart_landfall_v1(&mut state, actor, false);
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let insects = token_copies_v1(&state, actor, insect_def);
    assert_eq!(insects.len(), if elspeth { 2 } else { 1 }, "{insects:?}");
    assert!(
        token_receipts_v1(&state).is_empty(),
        "fallback Insects only"
    );
    let created: Vec<usize> = (0..state.engine.event_history.len())
        .filter(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::CreateToken { token_def, .. }) if *token_def == insect_def
            )
        })
        .collect();
    println!("fallback Green Insect creations at {created:?}");
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(state.objects.get(nantuko).zone, Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(insects[0]));
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(insects[0]),
        "bestowed on the first Insect"
    );
    (state, insects, insect_def)
}

/// The text of a caught panic.
fn panic_text_v1(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
        .unwrap_or_default()
}

/// Records whether reanimating the opponent's Phyrexian Metamorph as a copy
/// of `donor`, on a clone of `state`, holds against `refuse`, printing it.
/// The engine validates the copy entry on every advance, so a refusal of
/// genuine play halts the game as the Metamorph enters; the halt is caught
/// and recorded, so every check runs on earlier code too. A panic with no
/// halt recorded is wrong, never a refusal.
fn reanimated_verdict_v1(
    wrong: &mut Vec<String>,
    label: &str,
    (state, actor, donor): (&GameState, PlayerId, ObjectId),
    refuse: bool,
) {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let mut game = state.clone();
    let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reanimate_metamorph_copying_v1(&mut game, actor, donor);
    }));
    let outcome = match played {
        Ok(()) => match validate_retained(&game) {
            Ok(()) => "held".to_string(),
            Err(error) => format!("refused ({error})"),
        },
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            match game.engine.halted {
                Some(halt) => {
                    format!("refused (halted as the Metamorph entered: {halt:?}; {first})")
                }
                None => format!("setup panic: {first}"),
            }
        }
    };
    let right = if refuse {
        outcome.starts_with("refused")
    } else {
        outcome == "held"
    };
    let expected = if refuse { "refused" } else { "held" };
    let line = format!(
        "{} {label}: expected {expected}, {outcome}",
        if right { "ok" } else { "WRONG" }
    );
    println!("{line}");
    if !right {
        wrong.push(line);
    }
}

/// Review of PR #1173 at 12afcb5ff (legal-play objection, ruled class (a)):
/// Springheart's trigger conservation counts an authenticated paid copy's
/// creation once, through its receipt's identity, never also as a declined
/// payment, while fallback Insects, single or doubled, stay counted.
/// - Three landfalls: one fallback Insect, then two paid copies of it in
///   separate resolutions, each itself a Green Insect token. The Metamorph
///   copying either paid copy holds (prefix and total bounds).
/// - The same game with the first paid copy's receipt naming the fallback
///   Insect's creation (a naked claim that binds nothing): the first paid
///   copy's creation is no longer exempt and the fallback Insect is still
///   counted, so the Metamorph copying the second paid copy is refused
///   (four outcomes for three landfalls). Exempting by the claimed position
///   alone would hold it.
/// - The finished genuine game, the Metamorph copying the second paid copy,
///   holds; on a clone, the first paid receipt alone altered is refused
///   each time, since a receipt lowering the fallback count faces the
///   identity and chronology checks of its own copy: its identity set to
///   zero, or to a published cast's identity; or the receipt moved onto the
///   second resolution's identity and made the sibling just before the
///   second receipt, a batch whose creations span an upkeep and a landfall
///   (separate resolutions). Fail-before pin for these three: a6ca359e3.
/// - Doubled under Elspeth, Storm Slayer: two fallback Insects from one
///   creation (one declined outcome), then a doubled paid copy of one (one
///   identity, two creations). The Metamorph copying either sibling holds:
///   every paid creation of the batch is exempt, siblings included. The
///   creations' positions are printed.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one. Through 4ff2e059d the genuine checks halt.
#[test]
fn flat_v9_springheart_paid_insect_copies_are_not_declined_outcomes() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();

    let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    assert_eq!(receipts.len(), 2, "two paid copies: {receipts:?}");
    for (k, &(_, copy, _)) in receipts.iter().enumerate() {
        assert_eq!(state.objects.get(copy).card_def, insect_def);
        reanimated_verdict_v1(
            &mut wrong,
            &format!("three landfalls: the Metamorph copies paid copy {k}"),
            (&state, actor, copy),
            false,
        );
    }
    let fallback = (0..receipts[0].2)
        .rev()
        .find(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::CreateToken { object, .. }) if *object == insects[0]
            )
        })
        .expect("the fallback Insect's creation");
    reanimated_verdict_v1(
        &mut wrong,
        "three landfalls: the first paid copy's receipt naming the fallback Insect's creation, the Metamorph copying the second",
        (
            &with_token_record_field_v1(&state, receipts[0].1, "create_at", fallback.into()),
            actor,
            receipts[1].1,
        ),
        true,
    );

    let mut copied_second = state.clone();
    reanimate_metamorph_copying_v1(&mut copied_second, actor, receipts[1].1);
    let label = "three landfalls, the Metamorph copying the second paid copy";
    verdict_v1(
        &mut wrong,
        &format!("{label}: genuine"),
        &copied_second,
        false,
    );
    let cast = copied_second
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } => Some(receipt.stack_item_id.0),
            _ => None,
        })
        .expect("a published cast");
    for (what, identity) in [("zero", 0), ("a published cast's identity", cast)] {
        verdict_v1(
            &mut wrong,
            &format!("{label}: the first paid receipt's identity set to {what}"),
            &with_token_record_field_v1(
                &copied_second,
                receipts[0].1,
                "stack_item",
                identity.into(),
            ),
            true,
        );
    }
    let second = provenance_identities_v1(&copied_second, "TokenCopyCreated")[1];
    let (first_at, second_at) = (receipts[0].0, receipts[1].0);
    let row = serde_json::to_value(
        copied_second
            .engine
            .event_history
            .get(second_at + 1)
            .unwrap(),
    )
    .unwrap();
    let kind = row
        .as_object()
        .and_then(|object| object.keys().next().cloned())
        .or_else(|| row.as_str().map(str::to_string))
        .unwrap_or_default();
    let merged =
        with_token_record_field_v1(&copied_second, receipts[0].1, "stack_item", second.into());
    let merged = with_rows_exchanged_v1(&merged, first_at, second_at + 1);
    let merged = with_rows_exchanged_v1(&merged, second_at, second_at + 1);
    verdict_v1(
        &mut wrong,
        &format!(
            "{label}: the first paid receipt moved onto the second resolution's identity as the sibling just before the second receipt (the {kind} row after it moved to its place)"
        ),
        &merged,
        true,
    );

    for copied in [0, 1] {
        let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, true);
        let identities = next_turn_landfall_v1(&mut state, actor);
        let receipts = token_receipts_v1(&state);
        assert!(
            receipts.len() == 2 && matches!(identities.as_slice(), [a, b] if a == b),
            "a doubled paid copy under one identity: {receipts:?} {identities:?} ({insects:?})"
        );
        assert_eq!(state.objects.get(receipts[copied].1).card_def, insect_def);
        println!("doubled: paid receipts (position, token, creation) {receipts:?}");
        reanimated_verdict_v1(
            &mut wrong,
            &format!("doubled: the Metamorph copies paid sibling {copied}"),
            (&state, actor, receipts[copied].1),
            false,
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Giver of Runes' protection choices: green, and colorless (white, blue,
/// black, red, green, then colorless).
const GIVER_GREEN_V1: u16 = 4;
const GIVER_COLORLESS_V1: u16 = 5;

/// The genuine Giver of Runes board. `actor` controls two Llanowar Elves (the
/// host and a bystander) and two Giver of Runes, and casts Springheart
/// Nantuko bestowed on the host. The first Giver then gives the bystander
/// protection from colorless (a recorded target of another stack item,
/// logged after Nantuko resolved and before its landfall copy). `actor`
/// plays a Forest and pays for the landfall copy of the host. Returns the
/// game, the host, the bystander, the first Giver, the second Giver,
/// Nantuko and the paid copy.
#[allow(clippy::type_complexity)]
fn springheart_bestowed_with_giver_v1(
    actor: PlayerId,
) -> (GameState, [ObjectId; 2], [ObjectId; 2], ObjectId, ObjectId) {
    let mut state = ready_v1(actor);
    let host = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let bystander = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let givers = [
        put(&mut state, actor, "Giver of Runes", Zone::Battlefield),
        put(&mut state, actor, "Giver of Runes", Zone::Battlefield),
    ];
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(host));
    giver_protection_v1(&mut state, givers[0], bystander, GIVER_COLORLESS_V1);
    springheart_landfall_v1(&mut state, actor, false);
    let receipts = token_receipts_v1(&state);
    let [(_, copy, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    (state, [host, bystander], givers, nantuko, *copy)
}

/// `giver` gives `creature` protection from the choice `option`; the game
/// then plays on until idle.
fn giver_protection_v1(state: &mut GameState, giver: ObjectId, creature: ObjectId, option: u16) {
    activate_v1(state, giver, 0, &[Target::Object(creature)]);
    run_until_v1(state, idle_v1, |_, decision| {
        matches!(decision, Decision::ChooseEffectOption { .. })
            .then_some(Action::ChooseEffectOption(option))
    });
}

/// The live link of `object` (its current generation).
fn live_link_v1(state: &GameState, object: ObjectId) -> crate::state::ObjectLinkV4 {
    crate::state::ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// The `TokenCopyCreated` record of `token`, as JSON.
fn token_receipt_json_v1(state: &GameState, token: ObjectId) -> serde_json::Value {
    state
        .engine
        .event_history
        .iter()
        .find_map(|event| {
            let value = serde_json::to_value(event).unwrap();
            let record = value["CopyEntryProvenanceV1"]["journal"]["TokenCopyCreated"].clone();
            (record["token"]["object"].as_u64() == Some(u64::from(token.0))).then_some(record)
        })
        .expect("the token's receipt")
}

/// `state` with the history row at `at` rewritten by `edit` (as JSON).
fn with_history_row_v1(
    state: &GameState,
    at: usize,
    edit: impl FnOnce(&mut serde_json::Value),
) -> GameState {
    let mut altered = state.clone();
    let history = &mut altered.engine.event_history;
    let mut row = serde_json::to_value(history.remove(at)).unwrap();
    edit(&mut row);
    history
        .insert(at, serde_json::from_value(row).unwrap())
        .unwrap();
    altered
}

/// `state` with `row` (as JSON) inserted into the history at `at`, every
/// later row one place later.
fn with_history_row_inserted_v1(state: &GameState, at: usize, row: serde_json::Value) -> GameState {
    let mut altered = state.clone();
    altered
        .engine
        .event_history
        .insert(at, serde_json::from_value(row).unwrap())
        .unwrap();
    altered
}

/// `state` with the history row at `from` moved to just after the row now
/// at `after` (`from < after`), the rows between one place earlier.
fn with_history_row_moved_v1(state: &GameState, from: usize, after: usize) -> GameState {
    let mut altered = state.clone();
    let history = &mut altered.engine.event_history;
    let row = history.remove(from);
    history.insert(after, row).unwrap();
    altered
}

/// The position of the `Targeted` row naming `target` for `stack_item`.
fn targeted_row_v1(
    state: &GameState,
    target: ObjectId,
    stack_item: crate::ids::StackItemId,
) -> usize {
    (0..state.engine.event_history.len())
        .find(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::Targeted { target: named, targeting_stack_item, .. })
                    if *named == target && *targeting_stack_item == stack_item
            )
        })
        .expect("the target row")
}

/// Ruling of 2026-12-11 on PR #1173 (class (a)). Springheart Nantuko,
/// bestowed on Llanowar Elves, pays for its landfall copy of them; the
/// receipt records the Elves as the donor and, in its producer contract, as
/// the trigger's host. Giver of Runes then gives the Elves protection from
/// green: Nantuko detaches into a creature (`unattach_illegal_bestow`, CR
/// 702.103e), both attachment links cleared, both objects the same
/// incarnations, no history row. A reanimated Phyrexian Metamorph copying
/// the paid copy holds while the protection lasts and after it ends: the
/// detached producer is reconciled with the trigger's recorded host and the
/// Bestow cast's recorded target (logged before its publication). It also
/// holds when the host instead dies to Lightning Bolt. On the finished
/// genuine game each edit is refused: the trigger's recorded host moved to
/// the second Giver, to the host's next generation, or removed; the Bestow
/// cast's original target moved to the second Giver, or unbound from the
/// cast; that wrong original target with the first Giver's later target row
/// rewritten to name the host under the Bestow cast's identity (logged once
/// Nantuko was on the battlefield, so it cannot stand in); and Nantuko
/// attached to the second Giver on the live board. Every check runs and
/// prints its verdict; the test fails at the end on any wrong one. Through
/// e7a846468 the genuine checks halt.
#[test]
fn flat_v9_springheart_copy_holds_after_its_bestow_host_gains_protection() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, [host, bystander], givers, nantuko, copy) =
        springheart_bestowed_with_giver_v1(actor);
    let (host_link, nantuko_link) = (live_link_v1(&state, host), live_link_v1(&state, nantuko));
    let receipt = token_receipt_json_v1(&state, copy);
    println!("the paid copy's receipt: {receipt}");
    assert_eq!(
        receipt["donor"],
        serde_json::to_value(host_link).unwrap(),
        "the receipt's donor is the host"
    );
    assert_eq!(
        receipt["producer"]["attached_to"],
        serde_json::to_value(host_link).unwrap(),
        "the trigger's recorded host is the host, this generation"
    );
    assert_eq!(
        (
            receipt["producer"]["source"].as_u64(),
            receipt["producer"]["zone_change_count"].as_u64()
        ),
        (
            Some(u64::from(nantuko.0)),
            Some(u64::from(nantuko_link.zone_change_count))
        ),
        "the producer is this Nantuko"
    );

    let mut departed = state.clone();
    let bolt = put(&mut departed, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut departed, actor, &[(ManaColor::R, 1)]);
    cast_v1(&mut departed, bolt, &[Target::Object(host)]);
    settle_choosing_v1(&mut departed, None);
    assert!(
        live_link_v1(&departed, host) != host_link
            && departed.objects.get(nantuko).v4.attached_to.is_none()
            && live_link_v1(&departed, nantuko) == nantuko_link,
        "the host died; Nantuko is detached, the same incarnation"
    );
    reanimated_verdict_v1(
        &mut wrong,
        "the host died: the Metamorph copies the paid copy",
        (&departed, actor, copy),
        false,
    );

    giver_protection_v1(&mut state, givers[1], host, GIVER_GREEN_V1);
    let detached = |state: &GameState| {
        state.objects.get(nantuko).v4.attached_to.is_none()
            && !state.objects.get(host).attachments.contains(&nantuko)
            && state.objects.get(nantuko).zone == Zone::Battlefield
            && state.objects.get(host).zone == Zone::Battlefield
            && live_link_v1(state, host) == host_link
            && live_link_v1(state, nantuko) == nantuko_link
    };
    assert!(
        detached(&state),
        "protection from green detaches Nantuko, both the same incarnations"
    );
    reanimated_verdict_v1(
        &mut wrong,
        "protection from green: the Metamorph copies the paid copy",
        (&state, actor, copy),
        false,
    );
    let mut later = state.clone();
    let turn = later.turn;
    run_until_v1(
        &mut later,
        |state, decision| {
            state.turn > turn && state.step == Step::Main1 && idle_v1(state, decision)
        },
        |_, _| None,
    );
    assert!(detached(&later), "still detached after the protection ends");
    reanimated_verdict_v1(
        &mut wrong,
        "after the protection ends: the Metamorph copies the paid copy",
        (&later, actor, copy),
        false,
    );

    let mut finished = state.clone();
    let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reanimate_metamorph_copying_v1(&mut finished, actor, copy);
    }));
    let cast = finished
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == nantuko => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("Nantuko's Bestow cast");
    let original = targeted_row_v1(&finished, host, cast);
    let first_giver = finished
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::Targeted {
                target,
                targeting_stack_item,
                ..
            } if *target == bystander => Some(*targeting_stack_item),
            _ => None,
        })
        .expect("the first Giver's target row");
    let later_row = targeted_row_v1(&finished, bystander, first_giver);
    let producer_with = |attached_to: Option<serde_json::Value>| {
        let mut producer = token_receipt_json_v1(&finished, copy)["producer"].clone();
        match attached_to {
            Some(link) => producer["attached_to"] = link,
            None => {
                producer.as_object_mut().unwrap().remove("attached_to");
            }
        }
        with_token_record_field_v1(&finished, copy, "producer", producer)
    };
    let wrong_original = with_history_row_v1(&finished, original, |row| {
        row["Targeted"]["target"] = givers[1].0.into();
    });
    let substituted = with_history_row_v1(&wrong_original, later_row, |row| {
        row["Targeted"]["target"] = host.0.into();
        row["Targeted"]["target_zone_change_count"] = host_link.zone_change_count.into();
        row["Targeted"]["targeting_stack_item"] = cast.0.into();
    });
    let mut attached_elsewhere = finished.clone();
    attached_elsewhere.objects.get_mut(nantuko).v4.attached_to =
        Some(live_link_v1(&finished, givers[1]));
    attached_elsewhere
        .objects
        .get_mut(givers[1])
        .attachments
        .push(nantuko);
    let negatives = [
        (
            "the trigger's recorded host moved to the second Giver",
            producer_with(Some(
                serde_json::to_value(live_link_v1(&finished, givers[1])).unwrap(),
            )),
        ),
        (
            "the trigger's recorded host moved to the host's next generation",
            producer_with(Some(serde_json::json!({
                "object": host.0,
                "zone_change_count": host_link.zone_change_count + 1
            }))),
        ),
        ("the trigger's recorded host removed", producer_with(None)),
        (
            "the Bestow cast's original target moved to the second Giver",
            wrong_original,
        ),
        (
            "the Bestow cast's original target unbound from the cast",
            with_history_row_v1(&finished, original, |row| {
                row["Targeted"]["targeting_stack_item"] = first_giver.0.into();
            }),
        ),
        (
            "that wrong original target, with the first Giver's later target row naming the host under the Bestow cast's identity",
            substituted,
        ),
        (
            "Nantuko attached to the second Giver on the live board",
            attached_elsewhere,
        ),
    ];
    for (edit, altered) in negatives {
        let label = format!("after genuine play: {edit}");
        if played.is_err() {
            let line = format!("WRONG {label}: not reached, the genuine copy halted");
            println!("{line}");
            wrong.push(line);
        } else {
            verdict_v1(&mut wrong, &label, &altered, true);
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// `state` after the opponent's Phyrexian Metamorph is reanimated as a copy
/// of `donor`. A panic is reported, never hidden: as the engine's halt (a
/// refusal of genuine play, the game's `halted` set) or as a setup panic
/// with its message.
fn reanimated_v1(state: &GameState, actor: PlayerId, donor: ObjectId) -> Result<GameState, String> {
    let mut game = state.clone();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reanimate_metamorph_copying_v1(&mut game, actor, donor);
    })) {
        Ok(()) => Ok(game),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            Err(match game.engine.halted {
                Some(halt) => format!("the genuine copy halted ({halt:?}; {first})"),
                None => format!("setup panic, not a halt: {first}"),
            })
        }
    }
}

/// One edit of a finished genuine game: its label and the edit.
type GameEditV1<'a> = (&'a str, &'a dyn Fn(&GameState) -> GameState);

/// Records the genuine verdict on `finished` (held), or a wrong one naming
/// why there is no finished game (a halt or a setup panic), and then each
/// edit's verdict (refused), or a wrong "not reached" with that reason.
fn finished_verdicts_v1(
    wrong: &mut Vec<String>,
    label: &str,
    finished: &Result<GameState, String>,
    edits: &[GameEditV1<'_>],
) {
    match finished {
        Ok(game) => verdict_v1(wrong, &format!("{label}: genuine"), game, false),
        Err(reason) => {
            let line = format!("WRONG {label}: genuine: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }
    for &(edit, apply) in edits {
        let edit_label = format!("{label}: {edit}");
        match finished {
            Ok(game) => verdict_v1(wrong, &edit_label, &apply(game), true),
            Err(reason) => {
                let line = format!("WRONG {edit_label}: not reached: {reason}");
                println!("{line}");
                wrong.push(line);
            }
        }
    }
}

/// `state` with the paid copy's receipt `copy` naming `attached_to` (a
/// link, or None to remove it) as the trigger's recorded host.
fn with_recorded_host_v1(
    state: &GameState,
    copy: ObjectId,
    attached_to: Option<serde_json::Value>,
) -> GameState {
    let mut producer = token_receipt_json_v1(state, copy)["producer"].clone();
    match attached_to {
        Some(link) => producer["attached_to"] = link,
        None => {
            producer.as_object_mut().unwrap().remove("attached_to");
        }
    }
    with_token_record_field_v1(state, copy, "producer", producer)
}

/// The genuine Misdirection board: `actor` controls two Llanowar Elves and
/// Giver of Runes and casts Springheart Nantuko bestowed on the first; the
/// opponent, with {3}{U}{U} in pool, casts Misdirection (offered while the
/// Bestow spell is on the stack) and changes the Bestow spell's target to
/// the second (a retarget the engine records under the same identity), so
/// Nantuko enters attached to it; `actor` plays a Forest and pays for the landfall
/// copy of the second Elves. Returns the game, both Elves, Giver of Runes,
/// Nantuko and the paid copy.
fn springheart_retargeted_bestow_v1(
    actor: PlayerId,
) -> (GameState, [ObjectId; 2], ObjectId, ObjectId, ObjectId) {
    let mut state = ready_v1(actor);
    let first = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let giver = put(&mut state, actor, "Giver of Runes", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let misdirection = put(&mut state, actor.opponent(), "Misdirection", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    match next_v1(&mut state) {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(first)) =>
        {
            act_v1(&mut state, Action::ChooseTarget(Target::Object(first)));
        }
        other => panic!("expected the Bestow target, got {other:?}"),
    }
    add_mana_v1(
        &mut state,
        actor.opponent(),
        &[(ManaColor::U, 2), (ManaColor::C, 3)],
    );
    run_until_v1(
        &mut state,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player, .. } if *player != actor)
                && !state.stack.is_empty()
        },
        |_, _| None,
    );
    assert!(
        state
            .stack
            .iter()
            .any(|item| item.source == nantuko && item.targets == [Target::Object(first)]),
        "the Bestow spell is on the stack targeting the first Elves: {:#?}",
        state.stack
    );
    let offered = next_v1(&mut state);
    assert!(
        matches!(
            &offered,
            Decision::CastSpellOrPass { player, castable_spells, .. }
                if *player == actor.opponent() && castable_spells.contains(&misdirection)
        ),
        "the opponent's priority offers Misdirection: {offered:?}"
    );
    act_v1(&mut state, Action::CastSpell(misdirection));
    let spell_targeted = std::cell::Cell::new(false);
    let retargeted = std::cell::Cell::new(false);
    run_until_v1(&mut state, idle_v1, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => {
            Some(Action::ChooseCastMode(crate::engine::CastMode::Normal))
        }
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(nantuko)) =>
        {
            spell_targeted.set(true);
            Some(Action::ChooseTarget(Target::Object(nantuko)))
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(second)) =>
        {
            retargeted.set(true);
            Some(Action::ChooseEffectTarget(Target::Object(second)))
        }
        _ => None,
    });
    assert!(
        spell_targeted.get() && retargeted.get(),
        "Misdirection targeted the Bestow spell and its new target was chosen"
    );
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(second),
        "Misdirection moved the Bestow spell to the second Elves"
    );
    springheart_landfall_v1(&mut state, actor, false);
    let receipts = token_receipts_v1(&state);
    let [(_, copy, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    (state, [first, second], giver, nantuko, *copy)
}

/// Lead's source ruling on 0d61d37a4 (PR #1173). The historical Bestow
/// evidence binds the trigger's recorded host and the spell's actual entry.
/// - The host dies to Lightning Bolt: the Metamorph copying the paid copy
///   holds; on the finished game, the receipt's recorded trigger host moved
///   to the second Giver, to the host's next generation, or removed, is
///   each refused, although the cast's target still names the host.
/// - Giver of Runes' protection detaches Nantuko: the Metamorph copy holds;
///   the Nantuko entry row changed from the stack to the hand (the cast's
///   target and publication kept) is refused.
/// - Misdirection retargets the Bestow spell from the first Elves to the
///   second (recorded under the same identity), Nantuko enters attached to
///   the second, pays for a copy of it, and Giver of Runes' protection
///   detaches it: the Metamorph copy holds; the retarget row unbound from
///   the cast (so only the original target, the first Elves, remains) is
///   refused.
///
/// Every check runs and prints its verdict (eight); the test fails at the
/// end on any wrong one.
#[test]
fn flat_v9_springheart_historical_bestow_evidence_binds_host_and_entry() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();

    let (state, [host, _], givers, nantuko, copy) = springheart_bestowed_with_giver_v1(actor);
    let host_link = live_link_v1(&state, host);
    let mut departed = state.clone();
    let bolt = put(&mut departed, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut departed, actor, &[(ManaColor::R, 1)]);
    cast_v1(&mut departed, bolt, &[Target::Object(host)]);
    settle_choosing_v1(&mut departed, None);
    assert!(
        live_link_v1(&departed, host) != host_link
            && departed.objects.get(nantuko).v4.attached_to.is_none(),
        "the host died and Nantuko detached"
    );
    let giver_link = serde_json::to_value(live_link_v1(&departed, givers[1])).unwrap();
    let next_generation = serde_json::json!({
        "object": host.0,
        "zone_change_count": host_link.zone_change_count + 1
    });
    let to_giver: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_recorded_host_v1(game, copy, Some(giver_link.clone()));
    let to_next: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_recorded_host_v1(game, copy, Some(next_generation.clone()));
    let removed: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_recorded_host_v1(game, copy, None);
    finished_verdicts_v1(
        &mut wrong,
        "the host died",
        &reanimated_v1(&departed, actor, copy),
        &[
            (
                "the recorded trigger host moved to the second Giver",
                to_giver,
            ),
            (
                "the recorded trigger host moved to the host's next generation",
                to_next,
            ),
            ("the recorded trigger host removed", removed),
        ],
    );

    let mut detached = state.clone();
    giver_protection_v1(&mut detached, givers[1], host, GIVER_GREEN_V1);
    assert!(detached.objects.get(nantuko).v4.attached_to.is_none());
    let from_hand: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let entry = (0..game.engine.event_history.len())
            .find(|&at| {
                matches!(
                    game.engine.event_history.get(at),
                    Some(CommittedEvent::ZoneChange {
                        object,
                        from: Zone::Stack,
                        to: Zone::Battlefield,
                        ..
                    }) if *object == nantuko
                )
            })
            .expect("Nantuko's entry from the stack");
        with_history_row_v1(game, entry, |row| {
            row["ZoneChange"]["from"] = "Hand".into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "protection from green",
        &reanimated_v1(&detached, actor, copy),
        &[(
            "the Nantuko entry row changed from the stack to the hand",
            from_hand,
        )],
    );

    let (mut retargeted, [first, second], giver, nantuko, copy) =
        springheart_retargeted_bestow_v1(actor);
    giver_protection_v1(&mut retargeted, giver, second, GIVER_GREEN_V1);
    assert!(retargeted.objects.get(nantuko).v4.attached_to.is_none());
    let cast = retargeted
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == nantuko => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("Nantuko's Bestow cast");
    let unrelated = retargeted
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell != nantuko => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("Misdirection's cast");
    let original = targeted_row_v1(&retargeted, first, cast);
    let retarget = targeted_row_v1(&retargeted, second, cast);
    assert!(
        original < retarget,
        "the original target, then the retarget"
    );
    let unbound: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, retarget, |row| {
            row["Targeted"]["targeting_stack_item"] = unrelated.0.into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Misdirection's retarget, then protection from green",
        &reanimated_v1(&retargeted, actor, copy),
        &[("the retarget row unbound from the Bestow cast", unbound)],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// `state` with one field of the receipt of the token copy `copy` set
/// within its `part` (`producer` or `values`).
fn with_receipt_part_field_v1(
    state: &GameState,
    copy: ObjectId,
    (part, field): (&str, &str),
    value: serde_json::Value,
) -> GameState {
    let mut record = token_receipt_json_v1(state, copy)[part].clone();
    record[field] = value;
    with_token_record_field_v1(state, copy, part, record)
}

/// Test B's genuine game, continued: the fallback Green Insect, Nantuko
/// bestowed on it and the next turn's paid copy of it; then an attack-ready
/// Esika's Chariot, crewed by two Green Cat tokens, attacks, and its
/// trigger copies the fallback Insect: a Green Insect token with no receipt
/// and no landfall. Returns the game, the paid copy, the Chariot, the
/// fallback Insect and the Cats.
fn springheart_insect_with_chariot_copy_v1(
    actor: PlayerId,
) -> (GameState, ObjectId, ObjectId, ObjectId, [ObjectId; 2]) {
    let (mut state, nantuko, insect, insect_def) = springheart_insect_v1(actor);
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(insect));
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    let insects_before = token_copies_v1(&state, actor, insect_def).len();
    let lands = |state: &GameState| {
        state
            .engine
            .event_history
            .iter()
            .filter(|event| {
                matches!(event, CommittedEvent::ZoneChange { object, to: Zone::Battlefield, .. }
                    if state.objects.get(*object).name == "Forest")
            })
            .count()
    };
    let lands_before = lands(&state);
    let chariot = put(&mut state, actor, "Esika's Chariot", Zone::Battlefield);
    let cats = [
        put(&mut state, actor, "Green Cat Token", Zone::Battlefield),
        put(&mut state, actor, "Green Cat Token", Zone::Battlefield),
    ];
    for cat in cats {
        state.objects.get_mut(cat).v4.is_token = true;
    }
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::ActivateAbility(chariot, 0));
    for cat in cats {
        match next_v1(&mut state) {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(cat)) =>
            {
                act_v1(&mut state, Action::ChooseEffectTarget(Target::Object(cat)));
            }
            other => panic!("expected the crew choice of {cat:?}, got {other:?}"),
        }
    }
    match next_v1(&mut state) {
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => act_v1(&mut state, Action::FinishEffectSelection),
        other => panic!("expected the crew to be complete, got {other:?}"),
    }
    settle_choosing_v1(&mut state, None);
    run_until_v1(
        &mut state,
        |_, decision| matches!(decision, Decision::DeclareAttackers { .. }),
        |_, _| None,
    );
    act_v1(&mut state, Action::DeclareAttackers(vec![chariot]));
    let targeted = std::cell::Cell::new(false);
    run_until_v1(
        &mut state,
        |state, decision| state.step == Step::Main2 && idle_v1(state, decision),
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(insect)) =>
            {
                targeted.set(true);
                Some(Action::ChooseTarget(Target::Object(insect)))
            }
            _ => None,
        },
    );
    assert!(
        targeted.get(),
        "the Chariot's trigger targeted the fallback Insect"
    );
    assert_eq!(
        token_copies_v1(&state, actor, insect_def).len(),
        insects_before + 1,
        "the Chariot created a Green Insect token"
    );
    assert_eq!(
        token_receipts_v1(&state).len(),
        1,
        "no Springheart receipt for it"
    );
    assert_eq!(lands(&state), lands_before, "no further landfall");
    (state, paid, chariot, insect, cats)
}

/// Test B's genuine game with `prides` Ocelot Prides and Sol Rings put onto
/// `actor`'s battlefield before anything happens (ten nonland permanents for
/// the city's blessing, no landfall): the fallback Green Insect, Nantuko
/// bestowed on it, and the next turn's paid copy of it. With `doubler`,
/// Elspeth, Storm Slayer is put onto the battlefield once the paid copy
/// exists, so it doubles the Prides' end-step tokens. `actor` gains 1 life
/// that turn, so at its end step each Ocelot Pride makes a Cat and, with the
/// city's blessing, copies each token that entered this turn, the paid copy
/// among them: Green Insect tokens with no receipt and no landfall. With
/// `cats_before`, the engine's writer creates that many Cat Tokens for
/// `actor` on the paid copy's turn before its landfall, so they entered that
/// turn too and each Ocelot Pride copies them. With `servos` (round 7,
/// finding 1), Saheeli, Sublime Artificer is then put onto `actor`'s
/// battlefield with 5 loyalty, two Sol Ring casts make two Servos, and her
/// -2 makes the first a copy of the fallback Insect (an older model) until
/// end of turn: a Green Insect token that entered this turn, which the
/// Prides copy too, the unchanged second Servo between it and the paid
/// copy. With
/// `oko`, the opponent's Oko, Thief of Crowns (5 loyalty) and Food token were
/// put at the start, and on the opponent's next turn Oko's -5 exchanges the
/// Food for the first Ocelot Pride (a control change with no new
/// incarnation). The game then plays on to `actor`'s next main phase,
/// playing no land. Returns the game and the paid copy.
fn springheart_insect_with_pride_copy_v1(
    actor: PlayerId,
    prides: usize,
    doubler: bool,
    oko: bool,
    cats_before: usize,
    servos: bool,
) -> (GameState, ObjectId) {
    let mut state = ready_v1(actor);
    let pride_objects: Vec<ObjectId> = (0..prides)
        .map(|_| put(&mut state, actor, "Ocelot Pride", Zone::Battlefield))
        .collect();
    for _ in prides..10 {
        put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    }
    let thief = oko.then(|| {
        let thief = put(
            &mut state,
            actor.opponent(),
            "Oko, Thief of Crowns",
            Zone::Battlefield,
        );
        crate::planeswalker_v1::add_loyalty_counters(&mut state, thief, 5);
        let food = put(
            &mut state,
            actor.opponent(),
            "Food Token",
            Zone::Battlefield,
        );
        state.objects.get_mut(food).v4.is_token = true;
        (thief, food)
    });
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    // Ocelot Pride is a creature, so Bestow has a legal target and the
    // engine asks for the mode: Nantuko is cast as a creature.
    let mode = next_v1(&mut state);
    assert!(
        matches!(mode, Decision::ChooseSpellMode { .. }),
        "a Bestow target, so a mode choice: {mode:?}"
    );
    act_v1(&mut state, Action::ChooseSpellMode(0));
    settle_choosing_v1(&mut state, None);
    assert!(
        state.objects.get(nantuko).zone == Zone::Battlefield
            && state.objects.get(nantuko).v4.attached_to.is_none(),
        "Nantuko a creature, attached to nothing"
    );
    springheart_landfall_v1(&mut state, actor, false);
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let insects = token_copies_v1(&state, actor, insect_def);
    let [insect] = insects.as_slice() else {
        panic!("one Green Insect: {insects:?}");
    };
    let insect = *insect;
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(insect));
    // `next_turn_landfall_v1`, with the Cat Tokens created first.
    let bestowed = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > bestowed
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let cat_def = crate::card_def::card_id_by_name("Cat Token").unwrap();
    for _ in 0..cats_before {
        crate::event::propose_and_commit(
            &mut state,
            crate::event::ProposedEvent::create_token(cat_def, actor),
        );
    }
    assert_eq!(
        token_copies_v1(&state, actor, cat_def).len(),
        cats_before,
        "the Cat Tokens entered before the landfall"
    );
    if servos {
        let saheeli = put(
            &mut state,
            actor,
            "Saheeli, Sublime Artificer",
            Zone::Battlefield,
        );
        crate::planeswalker_v1::add_loyalty_counters(&mut state, saheeli, 5);
        let altered = servo_from_cast_v1(&mut state, actor);
        let unchanged = servo_from_cast_v1(&mut state, actor);
        saheeli_copy_v1(&mut state, saheeli, altered, insect);
        assert_eq!(
            state.objects.get(unchanged).card_def,
            crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::SERVO_TOKEN).unwrap(),
            "the second Servo unchanged"
        );
    }
    springheart_landfall_v1(&mut state, actor, false);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    if doubler {
        let walker = put(
            &mut state,
            actor,
            "Elspeth, Storm Slayer",
            Zone::Battlefield,
        );
        crate::planeswalker_v1::add_loyalty_counters(&mut state, walker, 5);
    }
    let lands = |state: &GameState| {
        state
            .engine
            .event_history
            .iter()
            .filter(|event| {
                matches!(event, CommittedEvent::ZoneChange { object, to: Zone::Battlefield, .. }
                    if state.objects.get(*object).name == "Forest")
            })
            .count()
    };
    let lands_before = lands(&state);
    let insects_before = token_copies_v1(&state, actor, insect_def).len();
    crate::event::propose_and_commit(&mut state, crate::event::ProposedEvent::life_gain(actor, 1));
    let turn = state.turn;
    if let Some((thief, food)) = thief {
        run_until_v1(
            &mut state,
            |state, decision| {
                state.active_player == actor.opponent()
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        activate_v1(
            &mut state,
            thief,
            2,
            &[Target::Object(food), Target::Object(pride_objects[0])],
        );
        settle_choosing_v1(&mut state, None);
        assert_eq!(
            state.objects.get(pride_objects[0]).controller,
            actor.opponent(),
            "Oko exchanged the Food for Ocelot Pride"
        );
    }
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    assert!(
        token_copies_v1(&state, actor, insect_def).len() > insects_before,
        "Ocelot Pride copied the paid Green Insect"
    );
    assert_eq!(
        token_receipts_v1(&state).len(),
        1,
        "no Springheart receipt for the copies"
    );
    assert_eq!(lands(&state), lands_before, "no further landfall");
    (state, paid)
}

/// Round 6 of PR #1173 (review of edfd38332). Genuine controls first:
/// - Esika's Chariot copies the fallback Green Insect in test B's game (a
///   receipt-free Green Insect, no landfall); the Metamorph copying the paid
///   copy holds (finding 1).
/// - Ocelot Pride, with life gained and the city's blessing, copies the paid
///   Green Insect at that turn's end step (receipt-free, no landfall); on the
///   next turn the Metamorph copying the paid copy holds (finding 1).
/// - In the Giver game, Aether Spellbomb returns the Bestow host to hand
///   and it is recast; the Metamorph copying the paid copy of it holds
///   (finding 2: a cast moves a card with no zone-change row).
///
/// Then four families of edits, each on a finished genuine game (which
/// holds) and each refused:
/// - Finding 3, the two-landfall doubled game: the copied first-batch
///   receipt exchanged with the first second-batch receipt, so it follows
///   the Metamorph's entry.
/// - Finding 4, the three-landfall Insect game with the second paid copy
///   copied: the first paid receipt's recorded trigger host removed; its
///   producer's zone set to the hand.
/// - Finding 5: in the doubled Elves game, the uncopied sibling's face set
///   to 2; in the two-landfall doubled game, the split-plus-CrimeCommitted
///   edit with the split sibling's producer zone set to the hand.
/// - Finding 6, the Misdirection game detached by protection: the original
///   Bestow target's generation set to 1.
///
/// The Chariot and Pride games also carry the lead's negative controls for
/// the receipt-free copy deduction, each refused: on the finished Chariot
/// game, the attack row naming another creature, the trigger's target a Cat,
/// the attack after the copy, the paid receipt's identity 0, the target at
/// an impossible generation, the target row under a published spell's
/// identity or under identity 0; before the Metamorph's entry, the
/// engine's writer committing a harmless separator and then an ordinary
/// creation of a new Green Insect token in the one attack's window. On the finished Pride game: no life gained, no Cat
/// creation, no city's blessing; before the Metamorph's entry, an upkeep
/// row after the paid receipt (no Insect entered that turn) and the only
/// life gain moved after the end step began. Further genuine games that
/// hold: two Ocelot Prides with Elspeth, Storm Slayer present at their end
/// step; and Ocelot Pride's copy followed on the opponent's turn by Oko,
/// Thief of Crowns exchanging the Pride away. Isolated controls: the first
/// paid receipt's producer owner the opponent, and the original Bestow
/// target's controller the opponent. Last, a genuine game that holds
/// against the former 16-start cap: two Ocelot Prides, no doubler, with 15
/// Cat Tokens created that turn before the paid copy, so 16 Cat creations
/// precede three separated Insect runs.
///
/// Every check runs and prints its verdict (thirty-one); the test fails at
/// the end on any wrong one.
#[test]
fn flat_v9_springheart_round6_genuine_play_and_receipt_evidence() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();

    let (chariot_game, paid, chariot, insect, cats) =
        springheart_insect_with_chariot_copy_v1(actor);
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let row_of = |game: &GameState, from: usize, test: &dyn Fn(&CommittedEvent) -> bool| {
        (from..game.engine.event_history.len())
            .find(|&at| game.engine.event_history.get(at).is_some_and(test))
            .expect("the evidence row")
    };
    let attack_of = |game: &GameState| {
        row_of(
            game,
            0,
            &|event| matches!(event, CommittedEvent::DeclaredAttacker { source, .. } if *source == chariot),
        )
    };
    let marker_of = |game: &GameState| {
        row_of(
            game,
            attack_of(game),
            &|event| matches!(event, CommittedEvent::Targeted { target, .. } if *target == insect),
        )
    };
    let copy_of = |game: &GameState| {
        row_of(
            game,
            marker_of(game),
            &|event| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == insect_def),
        )
    };
    let unrelated_attacker: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, attack_of(game), |row| {
            row["DeclaredAttacker"]["source"] = cats[0].0.into();
        })
    };
    let cat_target: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker_of(game), |row| {
            row["Targeted"]["target"] = cats[0].0.into();
        })
    };
    let copy_first: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let after = row_of(game, copy_of(game), &|event| {
            !matches!(event, CommittedEvent::CreateToken { .. })
        });
        with_rows_exchanged_v1(game, attack_of(game), after)
    };
    let paid_identity_zero: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_token_record_field_v1(game, paid, "stack_item", serde_json::json!(0))
    };
    let marker_generation: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker_of(game), |row| {
            row["Targeted"]["target_zone_change_count"] = serde_json::json!(1);
        })
    };
    let spell_marker: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let spell = game
            .engine
            .event_history
            .iter()
            .find_map(|event| match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt } => Some(receipt.stack_item_id),
                _ => None,
            })
            .expect("a published cast");
        with_history_row_v1(game, marker_of(game), |row| {
            row["Targeted"]["targeting_stack_item"] = spell.0.into();
        })
    };
    let marker_zero: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker_of(game), |row| {
            row["Targeted"]["targeting_stack_item"] = serde_json::json!(0);
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Esika's Chariot copied the fallback Insect",
        &reanimated_v1(&chariot_game, actor, paid),
        &[
            (
                "the Chariot's attack row naming a Cat instead",
                unrelated_attacker,
            ),
            ("the Chariot trigger's target a Green Cat", cat_target),
            (
                "the Chariot's attack row moved after its Insect copy",
                copy_first,
            ),
            ("the paid receipt's identity 0", paid_identity_zero),
            (
                "the Chariot trigger's target at generation 1",
                marker_generation,
            ),
            (
                "the Chariot trigger's target row under a published spell's identity",
                spell_marker,
            ),
            (
                "the Chariot trigger's target row under identity 0",
                marker_zero,
            ),
        ],
    );
    // Before the Metamorph's entry (a reanimation on the continued game, its
    // halt caught): on the genuine pre-entry board (the second main phase
    // after the one attack), the engine's writer commits a harmless
    // separator (the opponent gains 1 life) and then an ordinary creation of
    // a new Green Insect token for `actor`, with no further attack, landfall
    // or receipt, so the one attack's window holds two separate Insect runs.
    let mut second_run = chariot_game.clone();
    let written = second_run.engine.event_history.len();
    crate::event::propose_and_commit(
        &mut second_run,
        crate::event::ProposedEvent::life_gain(actor.opponent(), 1),
    );
    crate::event::propose_and_commit(
        &mut second_run,
        crate::event::ProposedEvent::create_token(insect_def, actor),
    );
    let separator_at = row_of(&second_run, written, &|event| {
        matches!(event, CommittedEvent::LifeGain { player, amount }
            if *player == actor.opponent() && *amount == 1)
    });
    let created_at = row_of(&second_run, written, &|event| {
        matches!(event, CommittedEvent::CreateToken { token_def, controller, .. }
            if *token_def == insect_def && *controller == actor)
    });
    let Some(CommittedEvent::CreateToken {
        object: created, ..
    }) = second_run.engine.event_history.get(created_at).cloned()
    else {
        unreachable!("the new Insect's creation row")
    };
    let copy_at = copy_of(&second_run);
    assert!(
        copy_at < written && separator_at < created_at,
        "the separator, then the new creation, after the Chariot's copy: \
         {copy_at}, {separator_at}, {created_at}"
    );
    assert!(
        ![chariot, insect, paid, cats[0], cats[1]].contains(&created)
            && !chariot_game.engine.event_history.iter().any(|event| {
                matches!(event, CommittedEvent::CreateToken { object, .. } if *object == created)
            }),
        "a distinct new Insect object"
    );
    assert!(
        (attack_of(&second_run) + 1..=created_at).all(|at| {
            !matches!(
                second_run.engine.event_history.get(at),
                Some(
                    CommittedEvent::DeclaredAttacker { .. }
                        | CommittedEvent::BeginningEndStep { .. }
                        | CommittedEvent::UpkeepBegan { .. }
                )
            )
        }),
        "no further attack, end step or turn before the new creation"
    );
    assert!(
        (written..second_run.engine.event_history.len()).all(|at| {
            !matches!(second_run.engine.event_history.get(at),
                Some(CommittedEvent::ZoneChange { object, to: Zone::Battlefield, .. })
                    if second_run.objects.get(*object).name == "Forest")
        }),
        "no landfall"
    );
    assert_eq!(
        token_receipts_v1(&second_run).len(),
        1,
        "no receipt for the new Insect"
    );
    reanimated_verdict_v1(
        &mut wrong,
        "Esika's Chariot: a new Green Insect created behind a separator in the one attack's window, the Metamorph copying the paid copy",
        (&second_run, actor, paid),
        true,
    );

    let (pride, paid) = springheart_insect_with_pride_copy_v1(actor, 1, false, false, 0, false);
    let gain_of = |game: &GameState| {
        (0..game.engine.event_history.len())
            .rev()
            .find(|&at| {
                matches!(
                    game.engine.event_history.get(at),
                    Some(CommittedEvent::LifeGain { amount, .. }) if *amount > 0
                )
            })
            .expect("the life gain")
    };
    let no_gain: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, gain_of(game), |row| {
            row["LifeGain"]["amount"] = serde_json::json!(0);
        })
    };
    let no_cat: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let cat = crate::card_def::card_id_by_name("Cat Token").unwrap();
        let treasure = crate::card_def::card_id_by_name("Treasure Token").unwrap();
        let at = row_of(
            game,
            gain_of(game),
            &|event| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == cat),
        );
        with_history_row_v1(game, at, |row| {
            row["CreateToken"]["token_def"] = treasure.into();
        })
    };
    let no_blessing: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let mut altered = game.clone();
        if let Some(blessing) = altered
            .eternal_v1
            .as_mut()
            .and_then(|eternal| eternal.e5b.city_blessing.get_mut(actor.index()))
        {
            *blessing = false;
        }
        altered
    };
    finished_verdicts_v1(
        &mut wrong,
        "Ocelot Pride copied the paid Insect at the end step",
        &reanimated_v1(&pride, actor, paid),
        &[
            ("the life gain's amount 0", no_gain),
            ("Ocelot Pride's Cat creation a Treasure instead", no_cat),
            ("the city's blessing absent", no_blessing),
        ],
    );
    // Before the Metamorph's entry (a reanimation on the edited game, its
    // halt caught): an upkeep row inserted right after the paid receipt, so
    // no Green Insect entered the Pride's turn; and the only life gain moved
    // to just after the end step began (the trigger needs it before).
    let paid_receipt = token_receipts_v1(&pride)[0].0;
    reanimated_verdict_v1(
        &mut wrong,
        "Ocelot Pride: an upkeep row inserted after the paid receipt, so no Insect entered that turn",
        (
            &with_history_row_inserted_v1(
                &pride,
                paid_receipt + 1,
                serde_json::json!({"UpkeepBegan": {"player": 0}}),
            ),
            actor,
            paid,
        ),
        true,
    );
    let gain_at = gain_of(&pride);
    let end_step_at = row_of(&pride, gain_at, &|event| {
        matches!(event, CommittedEvent::BeginningEndStep { .. })
    });
    reanimated_verdict_v1(
        &mut wrong,
        "Ocelot Pride: the only life gain moved to just after the end step began",
        (
            &with_history_row_moved_v1(&pride, gain_at, end_step_at),
            actor,
            paid,
        ),
        true,
    );
    let (two, paid) = springheart_insect_with_pride_copy_v1(actor, 2, true, false, 0, false);
    finished_verdicts_v1(
        &mut wrong,
        "two Ocelot Prides with Elspeth at their end step copied the paid Insect",
        &reanimated_v1(&two, actor, paid),
        &[],
    );
    let (exchanged, paid) = springheart_insect_with_pride_copy_v1(actor, 1, false, true, 0, false);
    finished_verdicts_v1(
        &mut wrong,
        "Ocelot Pride copied the paid Insect, then Oko exchanged it away",
        &reanimated_v1(&exchanged, actor, paid),
        &[],
    );

    let (mut recast, [host, _], _, nantuko, copy) = springheart_bestowed_with_giver_v1(actor);
    let host_link = live_link_v1(&recast, host);
    let bomb = put(&mut recast, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut recast, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut recast, bomb, 0, &[Target::Object(host)]);
    settle_choosing_v1(&mut recast, None);
    assert_eq!(recast.objects.get(host).zone, Zone::Hand);
    assert!(recast.objects.get(nantuko).v4.attached_to.is_none());
    add_mana_v1(&mut recast, actor, &[(ManaColor::G, 1)]);
    cast_v1(&mut recast, host, &[]);
    settle_choosing_v1(&mut recast, None);
    assert!(
        recast.objects.get(host).zone == Zone::Battlefield
            && live_link_v1(&recast, host) != host_link,
        "the host was recast, a later generation"
    );
    finished_verdicts_v1(
        &mut wrong,
        "the Bestow host returned to hand and recast",
        &reanimated_v1(&recast, actor, copy),
        &[],
    );

    let (mut doubled, receipts, _) = springheart_batch_v1(actor, 0, false);
    let identities = next_turn_landfall_v1(&mut doubled, actor);
    let [_, _, second, _] = identities.as_slice() else {
        panic!("two doubled batches: {identities:?}");
    };
    let all = token_receipts_v1(&doubled);
    assert_eq!(all.len(), 4, "{all:?}");
    let late: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_rows_exchanged_v1(game, all[0].0, all[2].0);
    let split_in_hand: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let split = with_token_record_field_v1(game, receipts[1].1, "stack_item", (*second).into());
        let moved = with_rows_exchanged_v1(&split, receipts[1].0, receipts[1].0 + 1);
        with_receipt_part_field_v1(&moved, receipts[1].1, ("producer", "zone"), "Hand".into())
    };
    finished_verdicts_v1(
        &mut wrong,
        "two landfalls, doubled, the first batch's first token copied",
        &Ok(doubled.clone()),
        &[
            (
                "the copied receipt exchanged with the second batch's first receipt",
                late,
            ),
            (
                "the split sibling after the CrimeCommitted row, its producer zone the hand",
                split_in_hand,
            ),
        ],
    );

    let (mut three, _, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut three, actor);
    next_turn_landfall_v1(&mut three, actor);
    let paid = token_receipts_v1(&three);
    assert_eq!(paid.len(), 2, "{paid:?}");
    let first_paid = paid[0].1;
    let host_removed: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_recorded_host_v1(game, first_paid, None);
    let producer_in_hand: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(game, first_paid, ("producer", "zone"), "Hand".into())
    };
    let producer_owner: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(
            game,
            first_paid,
            ("producer", "owner"),
            serde_json::json!(1),
        )
    };
    finished_verdicts_v1(
        &mut wrong,
        "three landfalls, the second paid copy copied",
        &reanimated_v1(&three, actor, paid[1].1),
        &[
            (
                "the first paid receipt's recorded trigger host removed",
                host_removed,
            ),
            (
                "the first paid receipt's producer zone the hand",
                producer_in_hand,
            ),
            (
                "the first paid receipt's producer owner the opponent",
                producer_owner,
            ),
        ],
    );

    let (elves, receipts, _) = springheart_batch_v1(actor, 0, false);
    let sibling = receipts[1].1;
    let face_two: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(
            game,
            sibling,
            ("values", "face_index"),
            serde_json::json!(2),
        )
    };
    finished_verdicts_v1(
        &mut wrong,
        "doubled Elves, the first token copied",
        &Ok(elves),
        &[("the uncopied sibling's face 2", face_two)],
    );

    let (mut retargeted, [first, second], giver, nantuko, copy) =
        springheart_retargeted_bestow_v1(actor);
    giver_protection_v1(&mut retargeted, giver, second, GIVER_GREEN_V1);
    assert!(retargeted.objects.get(nantuko).v4.attached_to.is_none());
    let cast = retargeted
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == nantuko => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("Nantuko's Bestow cast");
    let original = targeted_row_v1(&retargeted, first, cast);
    let original_generation: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, original, |row| {
            row["Targeted"]["target_zone_change_count"] = serde_json::json!(1);
        })
    };
    let original_controller: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, original, |row| {
            row["Targeted"]["targeting_controller"] = serde_json::json!(1);
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Misdirection's retarget, then protection from green",
        &reanimated_v1(&retargeted, actor, copy),
        &[
            (
                "the original Bestow target's generation set to 1",
                original_generation,
            ),
            (
                "the original Bestow target's controller the opponent",
                original_controller,
            ),
        ],
    );

    // The former 16-start cap (the lead's check of ca7e071aa): two Ocelot
    // Prides, no doubler, and 15 Cat Tokens created on the paid copy's turn
    // before its landfall. The first Pride's resolution makes its Cat and
    // copies those 15 Cats before it copies the Insect, so 16 Cat creations,
    // each with one eligible Insect, precede the three separated Insect runs;
    // the second Pride's Cat comes after the first run.
    let (crowded, paid) = springheart_insect_with_pride_copy_v1(actor, 2, false, false, 15, false);
    let cat_def = crate::card_def::card_id_by_name("Cat Token").unwrap();
    let history = &crowded.engine.event_history;
    let receipt_at = token_receipts_v1(&crowded)[0].0;
    let end_step = (receipt_at..history.len())
        .find(|&at| {
            matches!(history.get(at), Some(CommittedEvent::BeginningEndStep { active_player, .. })
                if *active_player == actor)
        })
        .expect("the paid copy's end step");
    let next_turn = (end_step..history.len())
        .find(|&at| matches!(history.get(at), Some(CommittedEvent::UpkeepBegan { .. })))
        .expect("the next turn");
    let (mut cats_first, mut runs, mut cat_after_run, mut open) = (0, 0, false, false);
    for at in end_step + 1..next_turn {
        let created = match history.get(at) {
            Some(CommittedEvent::CreateToken {
                token_def,
                controller,
                ..
            }) if *controller == actor => Some(*token_def),
            _ => None,
        };
        let is_insect = created == Some(insect_def);
        runs += usize::from(is_insect && !open);
        cats_first += usize::from(created == Some(cat_def) && runs == 0);
        cat_after_run |= created == Some(cat_def) && runs == 1;
        open = is_insect;
    }
    assert!(
        cats_first >= 16 && runs == 3 && cat_after_run,
        "16 Cat creations before three separated Insect runs: {cats_first} Cats first, \
         {runs} runs, a Cat after the first run: {cat_after_run}"
    );
    finished_verdicts_v1(
        &mut wrong,
        "two Ocelot Prides after 15 Cat Tokens that turn copied the paid Insect",
        &reanimated_v1(&crowded, actor, paid),
        &[],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// `actor` casts Sol Ring, a noncreature spell, and Saheeli, Sublime
/// Artificer's trigger makes a Servo token. Returns the new Servo.
fn servo_from_cast_v1(state: &mut GameState, actor: PlayerId) -> ObjectId {
    let servo_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::SERVO_TOKEN).unwrap();
    let before = token_copies_v1(state, actor, servo_def);
    let ring = put(state, actor, "Sol Ring", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::C, 1)]);
    cast_v1(state, ring, &[]);
    settle_choosing_v1(state, None);
    let servos: Vec<ObjectId> = token_copies_v1(state, actor, servo_def)
        .into_iter()
        .filter(|servo| !before.contains(servo))
        .collect();
    let [servo] = servos.as_slice() else {
        panic!("one new Servo: {servos:?}");
    };
    *servo
}

/// Saheeli, Sublime Artificer's -2: `host` becomes a copy of `model` until
/// end of turn, checked on the live board.
fn saheeli_copy_v1(state: &mut GameState, saheeli: ObjectId, host: ObjectId, model: ObjectId) {
    activate_v1(
        state,
        saheeli,
        0,
        &[Target::Object(host), Target::Object(model)],
    );
    settle_choosing_v1(state, None);
    assert_eq!(
        state.objects.get(host).card_def,
        state.objects.get(model).card_def,
        "Saheeli made {host:?} a copy of {model:?}"
    );
}

/// Esika's Chariot, put onto `actor`'s battlefield beside two Green Cat
/// tokens that crew it, attacks; its trigger targets and copies `target`,
/// and the game plays on to the second main phase. Returns the Chariot.
fn chariot_attack_copying_v1(state: &mut GameState, actor: PlayerId, target: ObjectId) -> ObjectId {
    let chariot = put(state, actor, "Esika's Chariot", Zone::Battlefield);
    let cats = [
        put(state, actor, "Green Cat Token", Zone::Battlefield),
        put(state, actor, "Green Cat Token", Zone::Battlefield),
    ];
    for cat in cats {
        state.objects.get_mut(cat).v4.is_token = true;
    }
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
    act_v1(state, Action::ActivateAbility(chariot, 0));
    for cat in cats {
        match next_v1(state) {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(cat)) =>
            {
                act_v1(state, Action::ChooseEffectTarget(Target::Object(cat)));
            }
            other => panic!("expected the crew choice of {cat:?}, got {other:?}"),
        }
    }
    match next_v1(state) {
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => act_v1(state, Action::FinishEffectSelection),
        other => panic!("expected the crew to be complete, got {other:?}"),
    }
    settle_choosing_v1(state, None);
    run_until_v1(
        state,
        |_, decision| matches!(decision, Decision::DeclareAttackers { .. }),
        |_, _| None,
    );
    act_v1(state, Action::DeclareAttackers(vec![chariot]));
    let targeted = std::cell::Cell::new(false);
    run_until_v1(
        state,
        |state, decision| state.step == Step::Main2 && idle_v1(state, decision),
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(target)) =>
            {
                targeted.set(true);
                Some(Action::ChooseTarget(Target::Object(target)))
            }
            _ => None,
        },
    );
    assert!(targeted.get(), "the Chariot's trigger targeted {target:?}");
    chariot
}

/// Test B's genuine game (the fallback Green Insect, Nantuko bestowed on it
/// and the next turn's paid copy of it), then Saheeli, Sublime Artificer,
/// put onto `actor`'s battlefield with 5 loyalty: a Sol Ring cast makes a
/// Servo, and her -2 makes it a copy of the fallback Insect until end of
/// turn. With `expired`, the game plays on to `actor`'s next main phase,
/// so the copy ended at cleanup and the Servo is a Servo again. Esika's
/// Chariot then attacks and its trigger copies the Servo: a Green Insect
/// token on the paid copy's turn, a Servo token after the expiry, with no
/// receipt and no landfall. Returns the game, the paid copy, the Servo and
/// the Chariot's copy.
fn springheart_servo_chariot_v1(
    actor: PlayerId,
    expired: bool,
) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let (mut state, nantuko, insect, insect_def) = springheart_insect_v1(actor);
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(insect));
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    let saheeli = put(
        &mut state,
        actor,
        "Saheeli, Sublime Artificer",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, saheeli, 5);
    let servo = servo_from_cast_v1(&mut state, actor);
    saheeli_copy_v1(&mut state, saheeli, servo, insect);
    assert_eq!(
        state.objects.get(servo).card_def,
        insect_def,
        "the Servo is a Green Insect"
    );
    let servo_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::SERVO_TOKEN).unwrap();
    if expired {
        let turn = state.turn;
        run_until_v1(
            &mut state,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        assert_eq!(
            state.objects.get(servo).card_def,
            servo_def,
            "Saheeli's copy ended at cleanup"
        );
    }
    let written = state.engine.event_history.len();
    chariot_attack_copying_v1(&mut state, actor, servo);
    let made = if expired { servo_def } else { insect_def };
    let copies: Vec<ObjectId> = (written..state.engine.event_history.len())
        .filter_map(|at| match state.engine.event_history.get(at) {
            Some(CommittedEvent::CreateToken {
                object,
                token_def,
                controller,
                ..
            }) if *token_def == made && *controller == actor => Some(*object),
            _ => None,
        })
        .collect();
    let [copy] = copies.as_slice() else {
        panic!("one Chariot copy of the Servo: {copies:?}");
    };
    assert_eq!(
        token_receipts_v1(&state).len(),
        1,
        "no Springheart receipt for it"
    );
    (state, paid, servo, *copy)
}

/// `actor` controls Ragavan, Nimble Pilferer, Llanowar Elves and Giver of
/// Runes, and Springheart Nantuko is on top of the opponent's library.
/// Ragavan attacks and deals combat damage: its trigger makes a Treasure
/// and exiles Nantuko, which `actor` may cast this turn. In the second main
/// phase `actor` casts it from exile, bestowed on the Elves (Ragavan's
/// permission; the opponent still owns it), plays a Forest and pays for the
/// landfall copy of the Elves. Returns the game, the Elves, Giver of Runes,
/// Nantuko and the paid copy.
fn springheart_ragavan_bestow_v1(
    actor: PlayerId,
) -> (GameState, ObjectId, ObjectId, ObjectId, ObjectId) {
    let mut state = ready_v1(actor);
    let owner = actor.opponent();
    let ragavan = put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let giver = put(&mut state, actor, "Giver of Runes", Zone::Battlefield);
    let nantuko = put(&mut state, owner, "Springheart Nantuko", Zone::Library);
    let library = &mut state.players[owner.index()].library;
    library.retain(|&card| card != nantuko);
    library.insert(0, nantuko);
    run_until_v1(
        &mut state,
        |_, decision| matches!(decision, Decision::DeclareAttackers { .. }),
        |_, _| None,
    );
    act_v1(&mut state, Action::DeclareAttackers(vec![ragavan]));
    run_until_v1(
        &mut state,
        |state, decision| state.step == Step::Main2 && idle_v1(state, decision),
        |_, _| None,
    );
    assert_eq!(
        state.objects.get(nantuko).zone,
        Zone::Exile,
        "Ragavan exiled Nantuko"
    );
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(
        matches!(next_v1(&mut state), Decision::CastSpellOrPass { castable_spells, .. }
            if castable_spells.contains(&nantuko)),
        "Nantuko castable from exile under Ragavan's permission"
    );
    act_v1(&mut state, Action::CastSpell(nantuko));
    let mode = next_v1(&mut state);
    assert!(
        matches!(mode, Decision::ChooseSpellMode { .. }),
        "a Bestow mode choice from exile: {mode:?}"
    );
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(elves));
    let live = state.objects.get(nantuko);
    assert_eq!(
        (
            live.zone,
            live.v4.attached_to.map(|link| link.object),
            live.owner,
            live.controller
        ),
        (Zone::Battlefield, Some(elves), owner, actor),
        "the opponent's Nantuko bestowed on the actor's Elves"
    );
    springheart_landfall_v1(&mut state, actor, false);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    (state, elves, giver, nantuko, *paid)
}

/// Plays on to `actor`'s next main phase, where `actor` plays a Forest
/// with {1}{G} in pool; the game stops at the first priority decision with
/// Springheart Nantuko's landfall trigger on the stack, unresolved.
fn next_turn_landfall_pending_v1(state: &mut GameState, actor: PlayerId) {
    let turn = state.turn;
    run_until_v1(
        state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let forest = put(state, actor, "Forest", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
    act_v1(state, Action::PlayLand(forest));
    run_until_v1(
        state,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. }) && !state.stack.is_empty()
        },
        |_, _| None,
    );
    assert!(
        state
            .stack
            .iter()
            .any(|row| state.objects.get(row.source).name == "Springheart Nantuko"),
        "the fourth landfall trigger waits on the stack"
    );
}

/// The B21 rebuild verdict (`assert_renumbered_copy_entries_hold_v1`, its
/// edits of the paid receipt's identity included) on a finished game, or a
/// wrong "not reached" naming why there is none.
fn finished_b21_verdict_v1(
    wrong: &mut Vec<String>,
    label: &str,
    actor: PlayerId,
    finished: &Result<GameState, String>,
) {
    match finished {
        Ok(game) => {
            let trigger = provenance_identities_v1(game, "TokenCopyCreated")[0];
            b21_verdict_v1(wrong, label, || {
                assert_renumbered_copy_entries_hold_v1(
                    label,
                    actor,
                    game,
                    (trigger, last_cast_identity_v1(game)),
                    "TokenCopyCreated",
                    false,
                    &[],
                );
            });
        }
        Err(reason) => {
            let line = format!("WRONG {label}: B21 not reached: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }
}

/// The position of the `Targeted` row naming `target` after `from`.
fn targeted_after_v1(state: &GameState, from: usize, target: ObjectId) -> usize {
    (from..state.engine.event_history.len())
        .find(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::Targeted { target: named, .. }) if *named == target
            )
        })
        .expect("the target row")
}

/// The departed Ragavan game continued (the lead's ruling of 20:58Z on
/// round 7): `actor` reanimates the opponent's Springheart Nantuko as a
/// creature, a second battlefield incarnation with no cast, paid receipt or
/// countered record; on `actor`'s next turn a Forest makes its fallback
/// Green Insect (Nantuko attached to nothing). With `exchanged`, on the
/// opponent's following turn Oko, Thief of Crowns' -5 first exchanges a
/// Food for it. Then Lightning Bolt, cast by its controller, kills it; its
/// departure row names that controller. The game then plays on to
/// `actor`'s main phase. Asserts both generations, the fallback, the one
/// paid receipt and the departure's controller; returns the game.
fn springheart_ragavan_returned_v1(
    departed: &GameState,
    actor: PlayerId,
    (nantuko, paid): (ObjectId, ObjectId),
    exchanged: bool,
) -> GameState {
    let mut state = departed.clone();
    let owner = actor.opponent();
    let first = token_receipt_json_v1(&state, paid)["producer"]["zone_change_count"]
        .as_u64()
        .expect("the paid receipt's producer generation");
    let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
    cast_v1(&mut state, reanimate, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    let live = state.objects.get(nantuko);
    assert_eq!(
        (live.zone, live.owner, live.controller, live.v4.attached_to),
        (Zone::Battlefield, owner, actor, None),
        "the opponent's Nantuko reanimated as the actor's creature"
    );
    let second = u64::from(live.zone_change_count);
    assert!(
        second > first + 1,
        "two incarnations: {first} then {second}"
    );
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let insects = token_copies_v1(&state, actor, insect_def).len();
    next_turn_landfall_v1(&mut state, actor);
    assert_eq!(
        token_copies_v1(&state, actor, insect_def).len(),
        insects + 1,
        "the second incarnation's fallback Green Insect"
    );
    assert_eq!(token_receipts_v1(&state).len(), 1, "one paid receipt");
    let killer = if exchanged {
        let thief = put(&mut state, owner, "Oko, Thief of Crowns", Zone::Battlefield);
        crate::planeswalker_v1::add_loyalty_counters(&mut state, thief, 5);
        let food = put(&mut state, owner, "Food Token", Zone::Battlefield);
        state.objects.get_mut(food).v4.is_token = true;
        run_until_v1(
            &mut state,
            |state, decision| {
                state.active_player == owner
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        activate_v1(
            &mut state,
            thief,
            2,
            &[Target::Object(food), Target::Object(nantuko)],
        );
        settle_choosing_v1(&mut state, None);
        assert_eq!(
            state.objects.get(nantuko).controller,
            owner,
            "Oko exchanged the Food for Nantuko"
        );
        owner
    } else {
        actor
    };
    let bolt = put(&mut state, killer, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, killer, &[(ManaColor::R, 1)]);
    cast_v1(&mut state, bolt, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    let history = &state.engine.event_history;
    let departure = (0..history.len())
        .rev()
        .find_map(|at| match history.get(at) {
            Some(CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                controller_before,
                ..
            }) if *object == nantuko => Some(*controller_before),
            _ => None,
        })
        .expect("the second incarnation's departure");
    assert_eq!(
        (departure, state.objects.get(nantuko).zone),
        (killer, Zone::Graveyard),
        "its departure row names its controller then"
    );
    if exchanged {
        let turn = state.turn;
        run_until_v1(
            &mut state,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
    }
    state
}

/// Round 7 of PR #1173 (independent review of d0c2221e7, the lead's rulings
/// of 20:35Z). Genuine writer controls and directly checkable receipt
/// structure, in six groups:
/// - Finding 1 (class (a)): Saheeli, Sublime Artificer's -2 makes a Servo,
///   from a Sol Ring cast, a copy of the fallback Green Insect. Esika's
///   Chariot copies that Servo the same turn: a Green Insect token, and the
///   Metamorph copying the paid copy holds, also under B21; with the
///   Saheeli application's record replaced by an unrelated row, its
///   identity set to zero, or its model moved to the paid copy without the
///   matching target pair, it is refused (a live or contradictory
///   application proves nothing). After the copy
///   ends at cleanup, the Chariot copies a Servo (holds); with that
///   creation recorded as a Green Insect it is refused. Ocelot Pride copies
///   such a Servo, entered that turn from an older model, then an unchanged
///   Servo, then the paid Insect: two separated Insect runs, which hold.
/// - Finding 2 (class (a)): Ragavan, Nimble Pilferer exiles the opponent's
///   Springheart Nantuko, which `actor` casts bestowed on Llanowar Elves and
///   pays for. Holds while attached; holds after Giver of Runes detaches it
///   and Lightning Bolt kills it, back in its owner's graveyard, also under
///   B21; the paid receipt's producer owner set to `actor` is refused. Then
///   `actor` reanimates it as a creature (a second incarnation with no cast
///   or receipt), it makes a fallback Insect and dies again under `actor`,
///   or after Oko exchanged it to the opponent: both hold.
/// - Finding 3 (class (b)): three landfalls, the Metamorph copying the first
///   paid copy, then a fourth landfall with its trigger pending (spare
///   capacity): holds; the second paid receipt's identity set to zero or to
///   a published cast's identity, its recorded trigger host removed, its
///   producer's zone the hand, or its producer's owner the opponent, is
///   refused.
/// - Finding 4 (class (b)): Esika's Chariot copying the fallback Insect
///   holds, also under B21; its trigger's target row moved onto Aether
///   Spellbomb's earlier activation identity is refused.
/// - Finding 5 (class (b)): in the doubled Elves game, with either sibling
///   copied, the other sibling's recorded `prototyped`, or its
///   `added_artifact` modification, set alone is refused.
/// - Finding 6 (class (b)): in the Misdirection game detached by
///   protection, the original Bestow target moved to the second Elves (so
///   the retarget changed nothing) is refused.
///
/// Every check runs and prints its verdict (thirty-one); the test fails
/// at the end on any wrong one.
#[test]
fn flat_v9_springheart_round7_writer_controls_and_receipt_structure() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let servo_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::SERVO_TOKEN).unwrap();
    let row_where = |game: &GameState, test: &dyn Fn(&serde_json::Value) -> bool| {
        (0..game.engine.event_history.len())
            .find(|&at| {
                test(&serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap())
            })
            .expect("the evidence row")
    };

    // Finding 1, Esika's Chariot, the same turn.
    let (servo_game, paid, _, _) = springheart_servo_chariot_v1(actor, false);
    let applied = row_where(&servo_game, &|row| {
        row["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"].is_object()
    });
    let no_application: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, applied, |row| {
            *row = serde_json::json!({"LifeGain": {"player": 1, "amount": 0}});
        })
    };
    let applied_field = |game: &GameState, field: &str, value: serde_json::Value| {
        with_history_row_v1(game, applied, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"][field] = value;
        })
    };
    let application_zero: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| applied_field(game, "stack_item", serde_json::json!(0));
    let model_moved: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        applied_field(
            game,
            "model",
            serde_json::json!({"object": paid.0, "zone_change_count": 0}),
        )
    };
    let finished = reanimated_v1(&servo_game, actor, paid);
    let label = "Esika's Chariot copied a Servo that Saheeli made a Green Insect";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            (
                "the Saheeli application's record replaced by an unrelated row",
                no_application,
            ),
            ("the Saheeli application's identity zero", application_zero),
            (
                "the Saheeli application's model moved to the paid copy without its target pair",
                model_moved,
            ),
        ],
    );
    finished_b21_verdict_v1(&mut wrong, label, actor, &finished);

    // Finding 1, Esika's Chariot after the copy ended.
    let (expired_game, paid, _, copy) = springheart_servo_chariot_v1(actor, true);
    let created = row_where(&expired_game, &|row| {
        row["CreateToken"]["object"].as_u64() == Some(u64::from(copy.0))
    });
    let as_insect: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, created, |row| {
            row["CreateToken"]["token_def"] = insect_def.into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Esika's Chariot copied a Servo after Saheeli's copy ended",
        &reanimated_v1(&expired_game, actor, paid),
        &[("the Chariot's copy recorded as a Green Insect", as_insect)],
    );

    // Finding 1, Ocelot Pride: a Servo made a Green Insect from the older
    // fallback Insect, an unchanged Servo, then the paid Insect, all entered
    // that turn, so the Pride's copies form two separated Insect runs.
    let (servo_pride, paid) =
        springheart_insect_with_pride_copy_v1(actor, 1, false, false, 0, true);
    let history = &servo_pride.engine.event_history;
    let receipt_at = token_receipts_v1(&servo_pride)[0].0;
    let end_step = (receipt_at..history.len())
        .find(|&at| {
            matches!(history.get(at), Some(CommittedEvent::BeginningEndStep { active_player, .. })
                if *active_player == actor)
        })
        .expect("the paid copy's end step");
    let next_turn = (end_step..history.len())
        .find(|&at| matches!(history.get(at), Some(CommittedEvent::UpkeepBegan { .. })))
        .expect("the next turn");
    let made: Vec<u16> = (end_step + 1..next_turn)
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::CreateToken {
                token_def,
                controller,
                ..
            }) if *controller == actor => Some(*token_def),
            _ => None,
        })
        .collect();
    let first = made.iter().position(|&def| def == insect_def);
    let last = made.iter().rposition(|&def| def == insect_def);
    assert!(
        first.is_some_and(|first| {
            last.is_some_and(|last| {
                first < last
                    && made[first + 1..last].contains(&servo_def)
                    && made.iter().filter(|&&def| def == insect_def).count() == 2
            })
        }),
        "the Pride's copies: a Green Insect, the unchanged Servo, the paid Insect's copy: {made:?}"
    );
    finished_verdicts_v1(
        &mut wrong,
        "Ocelot Pride copied a Servo that Saheeli made a Green Insect, an unchanged Servo and the paid Insect",
        &reanimated_v1(&servo_pride, actor, paid),
        &[],
    );

    // Finding 2, Ragavan, Nimble Pilferer.
    let (attached, elves, giver, nantuko, paid) = springheart_ragavan_bestow_v1(actor);
    finished_verdicts_v1(
        &mut wrong,
        "Ragavan's exile cast of the opponent's Nantuko, still attached",
        &reanimated_v1(&attached, actor, paid),
        &[],
    );
    let mut departed = attached.clone();
    giver_protection_v1(&mut departed, giver, elves, GIVER_GREEN_V1);
    assert!(
        departed.objects.get(nantuko).v4.attached_to.is_none(),
        "protection from green detached Nantuko"
    );
    let bolt = put(&mut departed, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut departed, actor, &[(ManaColor::R, 1)]);
    cast_v1(&mut departed, bolt, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut departed, None);
    let live = departed.objects.get(nantuko);
    assert_eq!(
        (live.zone, live.owner, live.controller),
        (Zone::Graveyard, actor.opponent(), actor.opponent()),
        "Nantuko died, back with its owner"
    );
    let owner_actor: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(game, paid, ("producer", "owner"), serde_json::json!(0))
    };
    let finished = reanimated_v1(&departed, actor, paid);
    let label = "Ragavan's exile cast, then Nantuko died in its owner's graveyard";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[("the paid receipt's producer owner the actor", owner_actor)],
    );
    finished_b21_verdict_v1(&mut wrong, label, actor, &finished);
    let returned_label = "Ragavan's Nantuko reanimated by the actor, its fallback Insect, then";
    for (exchanged, how) in [(false, "killed"), (true, "exchanged by Oko and killed")] {
        let returned =
            springheart_ragavan_returned_v1(&departed, actor, (nantuko, paid), exchanged);
        finished_verdicts_v1(
            &mut wrong,
            &format!("{returned_label} {how}"),
            &reanimated_v1(&returned, actor, paid),
            &[],
        );
    }

    // Finding 3, a pending fourth landfall gives spare trigger capacity.
    let (mut pending, _, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut pending, actor);
    next_turn_landfall_v1(&mut pending, actor);
    let receipts = token_receipts_v1(&pending);
    assert_eq!(receipts.len(), 2, "two paid copies: {receipts:?}");
    reanimate_metamorph_copying_v1(&mut pending, actor, receipts[0].1);
    next_turn_landfall_pending_v1(&mut pending, actor);
    let label =
        "four landfalls, the Metamorph copying the first paid copy, the fourth trigger pending";
    verdict_v1(&mut wrong, &format!("{label}: genuine"), &pending, false);
    let cast = pending
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } => Some(receipt.stack_item_id.0),
            _ => None,
        })
        .expect("a published cast");
    for (what, identity) in [("zero", 0), ("a published cast's identity", cast)] {
        verdict_v1(
            &mut wrong,
            &format!("{label}: the second paid receipt's identity set to {what}"),
            &with_token_record_field_v1(&pending, receipts[1].1, "stack_item", identity.into()),
            true,
        );
    }
    let second_paid = receipts[1].1;
    for (what, altered) in [
        (
            "recorded trigger host removed",
            with_recorded_host_v1(&pending, second_paid, None),
        ),
        (
            "producer's zone the hand",
            with_receipt_part_field_v1(
                &pending,
                second_paid,
                ("producer", "zone"),
                serde_json::json!("Hand"),
            ),
        ),
        (
            "producer's owner the opponent",
            with_receipt_part_field_v1(
                &pending,
                second_paid,
                ("producer", "owner"),
                serde_json::json!(1),
            ),
        ),
    ] {
        verdict_v1(
            &mut wrong,
            &format!("{label}: the second paid receipt's {what}"),
            &altered,
            true,
        );
    }

    // Finding 4, Esika's Chariot and Aether Spellbomb's earlier identity.
    let (chariot_game, paid, chariot, insect, _) = springheart_insect_with_chariot_copy_v1(actor);
    let bomb = chariot_game
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::Targeted {
                target,
                targeting_stack_item,
                ..
            } if chariot_game.objects.get(*target).name == "Springheart Nantuko" => {
                Some(*targeting_stack_item)
            }
            _ => None,
        })
        .expect("Aether Spellbomb's activation targeting Nantuko");
    assert!(
        !chariot_game.engine.event_history.iter().any(|event| {
            matches!(event, CommittedEvent::PublishedCastIdentityV1 { receipt }
                if receipt.stack_item_id == bomb)
        }),
        "an ability's identity, no cast's"
    );
    let attack = row_where(&chariot_game, &|row| {
        row["DeclaredAttacker"]["source"].as_u64() == Some(u64::from(chariot.0))
    });
    let marker = targeted_after_v1(&chariot_game, attack, insect);
    let bomb_marker: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["targeting_stack_item"] = bomb.0.into();
        })
    };
    let finished = reanimated_v1(&chariot_game, actor, paid);
    let label = "Esika's Chariot copied the fallback Insect";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[(
            "the Chariot trigger's target row under Aether Spellbomb's earlier identity",
            bomb_marker,
        )],
    );
    finished_b21_verdict_v1(&mut wrong, label, actor, &finished);

    // Finding 5, each sibling value field alone, either sibling copied.
    for copied in [0, 1] {
        let (doubled, receipts, _) = springheart_batch_v1(actor, copied, false);
        let (_, other, _) = receipts[1 - copied];
        let label = format!("doubled Elves, token {copied} copied");
        verdict_v1(&mut wrong, &format!("{label}: genuine"), &doubled, false);
        let mut values = token_receipt_json_v1(&doubled, other)["values"].clone();
        values["prototyped"] = true.into();
        verdict_v1(
            &mut wrong,
            &format!("{label}: the uncopied sibling's values prototyped"),
            &with_token_record_field_v1(&doubled, other, "values", values),
            true,
        );
        let mut values = token_receipt_json_v1(&doubled, other)["values"].clone();
        values["mods"]["added_artifact"] = true.into();
        verdict_v1(
            &mut wrong,
            &format!("{label}: the uncopied sibling's values with added_artifact"),
            &with_token_record_field_v1(&doubled, other, "values", values),
            true,
        );
    }

    // Finding 6, a retarget that changed nothing.
    let (mut retargeted, [first, second], giver, nantuko, copy) =
        springheart_retargeted_bestow_v1(actor);
    giver_protection_v1(&mut retargeted, giver, second, GIVER_GREEN_V1);
    let cast = retargeted
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == nantuko => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("Nantuko's Bestow cast");
    let original = targeted_row_v1(&retargeted, first, cast);
    let unchanged: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, original, |row| {
            row["Targeted"]["target"] = second.0.into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Misdirection's retarget, then protection from green",
        &reanimated_v1(&retargeted, actor, copy),
        &[(
            "the original Bestow target the second Elves, so the retarget changed nothing",
            unchanged,
        )],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// `state` played on by `play` on a clone, a halt caught: the game, or why
/// there is none: a refusal `play` records with its reason, a halt as play
/// went on, or a setup panic with no halt.
fn continued_v1(
    state: &GameState,
    play: impl FnOnce(&mut GameState) -> Result<(), String>,
) -> Result<GameState, String> {
    let mut game = state.clone();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play(&mut game))) {
        Ok(Ok(())) => Ok(game),
        Ok(Err(refusal)) => Err(refusal),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            Err(match game.engine.halted {
                Some(halt) => format!("the genuine play halted ({halt:?}; {first})"),
                None => format!("setup panic, not a halt: {first}"),
            })
        }
    }
}

/// Plays on to `actor`'s next main phase and makes a Springheart landfall
/// there, as `next_turn_landfall_v1`, answering the entering Phantasmal
/// Image token's as-enters copy choice with `model`.
fn next_turn_landfall_image_choosing_v1(state: &mut GameState, actor: PlayerId, model: ObjectId) {
    let turn = state.turn;
    run_until_v1(
        state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let forest = put(state, actor, "Forest", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
    act_v1(state, Action::PlayLand(forest));
    let chose = std::cell::Cell::new(false);
    run_until_v1(state, idle_v1, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if state.objects.get(*source).v4.is_token => {
            let (image, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?;
            let index = candidates
                .iter()
                .position(|&candidate| candidate == model)?;
            chose.set(image);
            Some(Action::ChooseEffectOption(
                u16::try_from(index + 1).unwrap(),
            ))
        }
        Decision::ChooseLegendPermanent { candidates, .. } => {
            Some(Action::ChooseLegendPermanent(candidates[0]))
        }
        _ => None,
    });
    assert!(chose.get(), "the entering Image token chose {model:?}");
}

/// The rulings of 21:19Z and 22:12Z on round 7, outside the 31 verdicts of
/// `flat_v9_springheart_round7_writer_controls_and_receipt_structure`:
/// - Item 1: in the same-turn Servo game Esika's Chariot copies, the
///   Saheeli application's recorded face set to 2, its values prototyped,
///   its source's zone the hand, or its source's owner the opponent, each
///   alone, is refused (a contradictory application buys no credit).
/// - Item 2 (it continues after item 3's branch): the fallback Insect, Nantuko
///   bestowed on it and the next
///   turn's paid copy of it; Lightning Bolt kills the fallback Insect and
///   Aether Spellbomb returns Nantuko; Superior Spider-Man enters as a copy
///   of Phantasmal Image from the graveyard (a 4/4 named Superior
///   Spider-Man); Nantuko is cast bestowed on it. A turn later the paid
///   landfall copy of it enters as a Phantasmal Image token and copies the
///   earlier paid Insect (creation, receipt, then its entry application, in
///   writer order); `actor` gains life and Ocelot Pride, with the city's
///   blessing, copies that token at the end step: a receipt-free Green
///   Insect, no other Insect having entered that turn. The Metamorph copying
///   the earlier paid Insect holds; with the token's entry application
///   naming the exiled Image card as its donor, with the token's receipt and
///   entry application rows exchanged, with its saved physical card
///   Llanowar Elves, or with its entry application's values adding the
///   artifact type its installed copy lacks, it is refused. Before Pride, on a
///   clone, a Metamorph copying the Image token itself holds (its receipt
///   describes the creation, its entry application the values in use);
///   with that receipt's identity zero it is refused.
/// - Item 3 (ruling of 23:18Z; no Metamorph copies the Image face, which
///   `copy_entry_v1::requirement` does not support): on a clone before the
///   first Spider-Man cast, Superior Spider-Man enters copying Llanowar
///   Elves from the graveyard, another Llanowar Elves on the battlefield,
///   and a reanimated Metamorph copies the 4/4 Elves-faced Spider-Man:
///   holds; with Spider-Man's entry application naming that battlefield
///   Elves as its donor (the same definition from an origin Spider-Man
///   cannot have) it is refused. Then Aether Spellbomb returns the original
///   Spider-Man and it is recast copying the graveyard Image: the
///   Metamorph's copy of its first incarnation still holds, also while the
///   recast is announced and pending (its retained check read then, a
///   refusal recorded with its reason). Last (16), the Metamorph's retained
///   copy naming the donor's next generation is refused.
///
/// Execution order: item 1 (1-5), item 3's branch (6, 7) and its later
/// incarnation (8), all before the main line's Spider-Man cast, then item
/// 2: the direct copy of the Image token (9, 10)
/// and Pride (11 to 15).
///
/// Every check runs and prints its verdict (sixteen); the test fails at the
/// end on any wrong one.
#[test]
fn flat_v9_springheart_round7_copy_definition_evidence() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let image_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE).unwrap();
    let row_where = |game: &GameState, test: &dyn Fn(&serde_json::Value) -> bool| {
        (0..game.engine.event_history.len())
            .find(|&at| {
                test(&serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap())
            })
            .expect("the evidence row")
    };

    // Item 1: the Saheeli application's directly checkable fields.
    let (servo_game, paid, _, _) = springheart_servo_chariot_v1(actor, false);
    let applied = row_where(&servo_game, &|row| {
        row["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"].is_object()
    });
    let applied_part = |game: &GameState, (part, field): (&str, &str), value: serde_json::Value| {
        with_history_row_v1(game, applied, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"][part][field] = value;
        })
    };
    let face_two: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| applied_part(game, ("values", "face_index"), serde_json::json!(2));
    let prototyped: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| applied_part(game, ("values", "prototyped"), serde_json::json!(true));
    let source_in_hand: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| applied_part(game, ("source", "zone"), serde_json::json!("Hand"));
    let source_owner: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| applied_part(game, ("source", "owner"), serde_json::json!(1));
    finished_verdicts_v1(
        &mut wrong,
        "Esika's Chariot copied a Servo that Saheeli made a Green Insect",
        &reanimated_v1(&servo_game, actor, paid),
        &[
            ("the Saheeli application's values on face 2", face_two),
            ("the Saheeli application's values prototyped", prototyped),
            (
                "the Saheeli application's source in the hand",
                source_in_hand,
            ),
            (
                "the Saheeli application's source owned by the opponent",
                source_owner,
            ),
        ],
    );

    // Item 2: Superior Spider-Man as Phantasmal Image, bestowed and copied.
    let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
    let nantuko = state.players[actor.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| state.objects.get(object).name == "Springheart Nantuko")
        .expect("Nantuko bestowed on the fallback Insect");
    put(&mut state, actor, "Ocelot Pride", Zone::Battlefield);
    for _ in 0..6 {
        put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    }
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, earlier, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let earlier = *earlier;
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    cast_v1(&mut state, bolt, &[Target::Object(insects[0])]);
    settle_choosing_v1(&mut state, None);
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(
        state.objects.get(nantuko).zone,
        Zone::Hand,
        "Nantuko returned"
    );
    let image_card = put(&mut state, actor, "Phantasmal Image", Zone::Graveyard);
    let spider = put(&mut state, actor, "Superior Spider-Man", Zone::Hand);

    // Item 3 (the ruling of 23:18Z), on a clone before the first Spider-Man
    // cast, the graveyard choices reversed so no Metamorph copies the Image
    // face: Superior Spider-Man enters copying Llanowar Elves from the
    // graveyard, another Llanowar Elves already on the battlefield, and a
    // reanimated Metamorph copies that Elves-faced Spider-Man.
    let elves_def = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let mut elves_branch = state.clone();
    let elves_card = put(&mut elves_branch, actor, "Llanowar Elves", Zone::Graveyard);
    let elves_live = put(
        &mut elves_branch,
        actor,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    add_mana_v1(
        &mut elves_branch,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)],
    );
    cast_v1(&mut elves_branch, spider, &[]);
    let chose_elves = std::cell::Cell::new(false);
    run_until_v1(
        &mut elves_branch,
        idle_v1,
        |state, decision| match decision {
            Decision::ChooseEffectOption { source, .. } if *source == spider => {
                let (_, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?;
                let index = candidates
                    .iter()
                    .position(|&candidate| candidate == elves_card)?;
                chose_elves.set(true);
                Some(Action::ChooseEffectOption(
                    u16::try_from(index + 1).unwrap(),
                ))
            }
            _ => None,
        },
    );
    let first_entry = row_where(&elves_branch, &|row| {
        row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"]["object"].as_u64()
            == Some(u64::from(spider.0))
    });
    let entry_record = serde_json::to_value(elves_branch.engine.event_history.get(first_entry))
        .unwrap()["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]
        .clone();
    assert!(
        chose_elves.get()
            && entry_record["donor"]["object"].as_u64() == Some(u64::from(elves_card.0))
            && entry_record["values"]["card_def"].as_u64() == Some(u64::from(elves_def))
            && elves_branch.objects.get(spider).card_def == elves_def
            && engine::effective_name(&elves_branch, spider) == "Superior Spider-Man",
        "Superior Spider-Man entered as a 4/4 copy of the graveyard Llanowar Elves: {entry_record}"
    );
    let first_copy = reanimated_v1(&elves_branch, actor, spider);
    let battlefield_donor: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let donor = live_link_v1(game, elves_live);
        with_history_row_v1(game, first_entry, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["donor"] =
                serde_json::to_value(donor).unwrap();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "the Metamorph copied Superior Spider-Man entered as the graveyard Llanowar Elves",
        &first_copy,
        &[(
            "Spider-Man's entry application naming the battlefield Llanowar Elves as its donor",
            battlefield_donor,
        )],
    );
    // Then, on that genuine branch, Aether Spellbomb returns the original
    // Spider-Man and it is recast copying the graveyard Image: a later
    // incarnation with another definition. The Metamorph's copy of the
    // first incarnation still stands.
    let recast = match &first_copy {
        Ok(game) => continued_v1(game, |game| {
            let first = game.objects.get(spider).zone_change_count;
            let bomb = put(game, actor, "Aether Spellbomb", Zone::Battlefield);
            add_mana_v1(game, actor, &[(ManaColor::U, 1)]);
            activate_v1(game, bomb, 0, &[Target::Object(spider)]);
            settle_choosing_v1(game, None);
            assert_eq!(
                game.objects.get(spider).zone,
                Zone::Hand,
                "Spider-Man returned"
            );
            let returned = game.objects.get(spider).zone_change_count;
            add_mana_v1(
                game,
                actor,
                &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)],
            );
            cast_v1(game, spider, &[]);
            // The ruling of 23:39Z: the announced recast, still pending, read
            // before the driver advances it. Its origin is the hand at the
            // returned generation, its live incarnation the next; the
            // retained Metamorph copy of the first incarnation must still
            // validate here, and a refusal is recorded with its reason.
            let live = game.objects.get(spider);
            let origin = live
                .v4
                .spell_cast_origin
                .as_ref()
                .map(|origin| (origin.origin_zone, origin.origin_zone_change_count));
            assert!(
                game.engine
                    .pending_cast
                    .as_ref()
                    .is_some_and(|pending| pending.spell == spider)
                    && live.zone == Zone::Stack
                    && origin == Some((Zone::Hand, returned))
                    && live.zone_change_count == returned + 1,
                "the recast announced and pending: origin {origin:?}, generation {}",
                live.zone_change_count
            );
            let abilities = crate::event::validate_copied_token_abilities_v1(game);
            let checkpoint = crate::linked_aura_operation_v1::entry_checkpoint_in_flight_v1(game);
            let retained =
                crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained(game);
            println!(
                "the pending recast: retained check {retained:?}, copied token abilities \
                 {abilities:?}, entry checkpoint in flight {checkpoint}"
            );
            retained.map_err(|error| {
                format!("the retained check refused the pending recast: {error}")
            })?;
            let chose_image = std::cell::Cell::new(false);
            run_until_v1(game, idle_v1, |state, decision| match decision {
                Decision::ChooseEffectOption { source, .. } if *source == spider => {
                    let (_, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?;
                    let index = candidates
                        .iter()
                        .position(|&candidate| candidate == image_card)?;
                    chose_image.set(true);
                    Some(Action::ChooseEffectOption(
                        u16::try_from(index + 1).unwrap(),
                    ))
                }
                _ => None,
            });
            let live = game.objects.get(spider);
            assert!(
                chose_image.get()
                    && live.zone == Zone::Battlefield
                    && live.zone_change_count > first
                    && live.card_def == image_def
                    && engine::effective_name(game, spider) == "Superior Spider-Man",
                "a later Spider-Man incarnation copying the graveyard Image"
            );
            Ok(())
        }),
        Err(reason) => Err(format!("not reached: {reason}")),
    };
    finished_verdicts_v1(
        &mut wrong,
        "Spider-Man returned and recast as the graveyard Image after the Metamorph copied it",
        &recast,
        &[],
    );

    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)],
    );
    cast_v1(&mut state, spider, &[]);
    let copied = std::cell::Cell::new(false);
    run_until_v1(&mut state, idle_v1, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if *source == spider => {
            let (_, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?;
            let index = candidates
                .iter()
                .position(|&candidate| candidate == image_card)?;
            copied.set(true);
            Some(Action::ChooseEffectOption(
                u16::try_from(index + 1).unwrap(),
            ))
        }
        _ => None,
    });
    assert!(
        copied.get()
            && state.objects.get(spider).card_def == image_def
            && engine::effective_name(&state, spider) == "Superior Spider-Man",
        "Superior Spider-Man entered as a 4/4 copy of the graveyard Image"
    );

    // Item 2, continued: bestow, the Image token's entry choice, Pride.
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(spider));
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(spider),
        "Nantuko bestowed on Superior Spider-Man"
    );
    next_turn_landfall_image_choosing_v1(&mut state, actor, earlier);
    let receipts = token_receipts_v1(&state);
    let [_, (receipt_at, token, create_at)] = receipts.as_slice() else {
        panic!("two paid copies: {receipts:?}");
    };
    let (receipt_at, token, create_at) = (*receipt_at, *token, *create_at);
    let entry_at = row_where(&state, &|row| {
        row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"]["object"].as_u64()
            == Some(u64::from(token.0))
    });
    let entry = serde_json::to_value(state.engine.event_history.get(entry_at).unwrap()).unwrap()
        ["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]
        .clone();
    assert!(
        create_at < receipt_at
            && receipt_at < entry_at
            && token_receipt_json_v1(&state, token)["values"]["card_def"].as_u64()
                == Some(u64::from(image_def))
            && entry["donor"]["object"].as_u64() == Some(u64::from(earlier.0))
            && state.objects.get(token).card_def == insect_def,
        "the Image token's creation, receipt (as the Image), then its entry application (copying \
         the earlier paid Insect), and a Green Insect now"
    );
    // The ruling of 22:21Z, item 1, on a clone before Pride: the Metamorph
    // copies the Image token itself (an as-enters choice, no targeting); its
    // receipt describes the creation, its entry application the values now.
    let direct_zero: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_token_record_field_v1(game, token, "stack_item", serde_json::json!(0))
    };
    finished_verdicts_v1(
        &mut wrong,
        "the Metamorph copied the Image token that entered copying the earlier paid Insect",
        &reanimated_v1(&state, actor, token),
        &[("the Image token's receipt identity zero", direct_zero)],
    );
    let upkeep = (0..create_at)
        .rev()
        .find(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::UpkeepBegan { .. })
            )
        })
        .expect("the turn's upkeep");
    crate::event::propose_and_commit(&mut state, crate::event::ProposedEvent::life_gain(actor, 1));
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let cat_def = crate::card_def::card_id_by_name("Cat Token").unwrap();
    let made: Vec<(usize, u16)> = (upkeep..state.engine.event_history.len())
        .filter_map(|at| match state.engine.event_history.get(at) {
            Some(CommittedEvent::CreateToken {
                token_def,
                controller,
                ..
            }) if *controller == actor => Some((at, *token_def)),
            _ => None,
        })
        .collect();
    let cat_at = made
        .iter()
        .find(|&&(_, def)| def == cat_def)
        .map(|&(at, _)| at);
    let insect_rows: Vec<usize> = made
        .iter()
        .filter(|&&(_, def)| def == insect_def)
        .map(|&(at, _)| at)
        .collect();
    assert!(
        cat_at.is_some_and(|cat| insect_rows.len() == 1 && insect_rows[0] > cat),
        "Ocelot Pride's Cat, then its one Green Insect copy of the Image token: {made:?}"
    );
    let swapped: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_rows_exchanged_v1(game, receipt_at, entry_at);
    // The ruling of 22:28Z: the live evidence of that token's entry copy.
    let saved_elves: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let mut altered = game.clone();
        altered
            .eternal_v1
            .as_mut()
            .and_then(|eternal| {
                eternal
                    .c8b
                    .permanent_copies
                    .iter_mut()
                    .find(|saved| saved.host.object == token)
            })
            .expect("the Image token's saved physical card")
            .card_def = elves_def;
        altered
    };
    let entry_artifact: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, entry_at, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]["mods"]
                ["added_artifact"] = true.into();
        })
    };
    let image_donor: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let exiled = live_link_v1(game, image_card);
        with_history_row_v1(game, entry_at, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["donor"] =
                serde_json::to_value(exiled).unwrap();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Ocelot Pride copied the Image token that entered copying the earlier paid Insect",
        &reanimated_v1(&state, actor, earlier),
        &[
            (
                "the Image token's entry application naming the exiled Image card as its donor",
                image_donor,
            ),
            (
                "the Image token's receipt and entry application rows exchanged",
                swapped,
            ),
            (
                "the Image token's saved physical card Llanowar Elves",
                saved_elves,
            ),
            (
                "the Image token's entry application values with added_artifact",
                entry_artifact,
            ),
        ],
    );
    // The ruling of 23:39Z: on the game where the Metamorph still retains
    // its copy of the Elves-faced Spider-Man, that retained copy naming the
    // donor's next generation, which never was on the battlefield then.
    let copied_row = |game: &GameState| {
        row_where(game, &|row| {
            row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["copied"]["source"]
                .as_u64()
                == Some(u64::from(spider.0))
        })
    };
    let next_generation: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let generation = game.objects.get(spider).zone_change_count + 1;
        with_history_row_v1(game, copied_row(game), |row| {
            row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["copied"]
                ["zone_change_count"] = generation.into();
        })
    };
    let label = "the retained Metamorph copy naming Spider-Man's next generation";
    match &first_copy {
        Ok(game) => verdict_v1(&mut wrong, label, &next_generation(game), true),
        Err(reason) => {
            let line = format!("WRONG {label}: not reached: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The `stack_item` of every copy-entry provenance record of `kind`, in
/// history order.
fn provenance_identities_v1(state: &GameState, kind: &str) -> Vec<u64> {
    state
        .engine
        .event_history
        .iter()
        .filter_map(|event| {
            let value = serde_json::to_value(event).unwrap();
            value["CopyEntryProvenanceV1"]["journal"][kind]["stack_item"].as_u64()
        })
        .collect()
}

/// Review of PR #1173 at 8e79bfd27, finding 2. Goblin Welder trades Black
/// Lotus for the Phyrexian Metamorph in its controller's graveyard (which
/// enters as a copy of the Welder): a copy producer's activation, published
/// by its identity. Then, with spellbench
/// neutral choices, Liquimetal Coating's activation is announced, and later
/// a Room door unlock leaves its announcement behind. Each announcement
/// holding the Welder publication's identity is refused; unedited, each
/// state passes.
#[test]
fn flat_v9_a_copy_producers_publication_keeps_its_identity_from_announcements() {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let actor = PlayerId::P0;
    let mut state = ready_v1(actor);
    let welder = put(&mut state, actor, "Goblin Welder", Zone::Battlefield);
    let lotus = put(&mut state, actor, "Black Lotus", Zone::Battlefield);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Graveyard);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { activatable_abilities, .. }
            if activatable_abilities.contains(&(welder, 0))
    ));
    act_v1(&mut state, Action::ActivateAbility(welder, 0));
    let pick = |legal: &[Target]| {
        [lotus, metamorph]
            .into_iter()
            .map(Target::Object)
            .find(|target| legal.contains(target))
    };
    run_until_v1(&mut state, idle_v1, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } => {
            pick(legal_targets).map(Action::ChooseTarget)
        }
        Decision::ChooseEffectTargets {
            legal_targets,
            source,
            ..
        } if *source != metamorph => pick(legal_targets).map(Action::ChooseEffectTarget),
        // Phyrexian Metamorph is 0/0: it enters as a copy of Goblin Welder.
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(welder)) =>
        {
            Some(Action::ChooseEffectTarget(Target::Object(welder)))
        }
        _ => None,
    });
    assert_eq!(state.objects.get(metamorph).zone, Zone::Battlefield);
    let publications: Vec<u64> = state
        .engine
        .event_history
        .iter()
        .filter_map(|event| {
            serde_json::to_value(event).unwrap()["CopyProducerAbilityPublishedV1"]["publication"]
                ["item"]
                .as_u64()
        })
        .collect();
    let [published] = publications.as_slice() else {
        panic!("one Welder publication: {publications:?}");
    };
    let published = crate::ids::StackItemId(*published);
    validate_retained(&state).unwrap_or_else(|error| panic!("genuine: {error}"));

    state.engine.spellbench_neutral_v1.choices = true;
    let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::ActivateAbility(coating, 0));
    let announced = state
        .engine
        .spellbench_neutral_v1
        .pending_activation
        .clone()
        .expect("Liquimetal Coating's activation is announced");
    assert_ne!(announced.v4.stack_item_id, published);
    validate_retained(&state).unwrap_or_else(|error| panic!("genuine announcement: {error}"));
    let mut claimed = state.clone();
    claimed
        .engine
        .spellbench_neutral_v1
        .pending_activation
        .as_mut()
        .unwrap()
        .v4
        .stack_item_id = published;
    assert!(
        validate_retained(&claimed).is_err(),
        "an announcement holds the published identity"
    );
    settle_choosing_v1(&mut state, None);

    let room = put(
        &mut state,
        actor,
        "Unholy Annex // Ritual Chamber",
        Zone::Battlefield,
    );
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { activatable_abilities, .. }
            if activatable_abilities.contains(&(room, 0))
    ));
    act_v1(&mut state, Action::ActivateAbility(room, 0));
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.engine.pending_activation.is_none());
    let mut retained = state.clone();
    retained
        .engine
        .spellbench_neutral_v1
        .pending_activation
        .as_mut()
        .expect("the unlock leaves its announcement")
        .v4
        .stack_item_id = published;
    validate_retained(&state).unwrap_or_else(|error| panic!("genuine retained row: {error}"));
    assert!(
        validate_retained(&retained).is_err(),
        "the retained Room row holds the published identity"
    );
}

/// Plays on until `stop`, answering the as-enters copy choice of `entering`
/// (Phantasmal Image's or Superior Spider-Man's roster) with `model`;
/// asserts that the choice was asked and answered.
fn entry_choosing_v1(
    state: &mut GameState,
    entering: ObjectId,
    model: ObjectId,
    stop: impl Fn(&GameState, &Decision) -> bool,
) {
    let chose = std::cell::Cell::new(false);
    run_until_v1(state, stop, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if *source == entering => {
            let (_, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?;
            let index = candidates
                .iter()
                .position(|&candidate| candidate == model)?;
            chose.set(true);
            Some(Action::ChooseEffectOption(
                u16::try_from(index + 1).unwrap(),
            ))
        }
        _ => None,
    });
    assert!(chose.get(), "{entering:?} entered choosing {model:?}");
}

/// The position of the `EntryCopyApplied` record whose host is `host` at
/// `generation`.
fn entry_application_row_v1(state: &GameState, host: ObjectId, generation: u32) -> usize {
    (0..state.engine.event_history.len())
        .find(|&at| {
            let row = serde_json::to_value(state.engine.event_history.get(at).unwrap()).unwrap();
            let named = &row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"];
            named["object"].as_u64() == Some(u64::from(host.0))
                && named["zone_change_count"].as_u64() == Some(u64::from(generation))
        })
        .expect("the entry application")
}

/// The positions of every move of `object` onto the battlefield.
fn battlefield_entries_v1(state: &GameState, object: ObjectId) -> Vec<usize> {
    (0..state.engine.event_history.len())
        .filter(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::ZoneChange { object: moved, to: Zone::Battlefield, .. })
                    if *moved == object
            )
        })
        .collect()
}

/// Review of PR #1173 at c1bcc9281, finding 1 (rulings 887-903). `actor`
/// bestows Springheart Nantuko on Llanowar Elves and casts Phantasmal Image
/// as a copy of the Elves, a nonland entry; Giver of Runes targets the
/// Image, which is sacrificed. Creeping Tar Pit is animated and Reanimate
/// returns the Image, which enters as a copy of Tar Pit: a land. Trigger
/// collection waits for that choice, so Springheart's landfall trigger
/// waits on the stack while the Image is a Tar Pit, and `actor` pays for the
/// copy of the Elves. Asserts the Image's two battlefield generations, each
/// entry application after its own entry row and naming its generation and
/// definition, and the paid copy created after the second application.
/// Returns the game (the Image still a Tar Pit), the Image, the paid copy
/// and the opponent's Wasteland.
fn springheart_image_tar_pit_v1(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let giver = put(&mut state, actor, "Giver of Runes", Zone::Battlefield);
    let wasteland = put(&mut state, actor.opponent(), "Wasteland", Zone::Battlefield);
    let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let elves_def = state.objects.get(elves).card_def;
    let tar_pit_def = state.objects.get(tar_pit).card_def;
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(elves));
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(elves),
        "Nantuko bestowed on the Elves"
    );
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    cast_v1(&mut state, image, &[]);
    entry_choosing_v1(&mut state, image, elves, idle_v1);
    let first = state.objects.get(image).zone_change_count;
    assert_eq!(
        (
            state.objects.get(image).zone,
            state.objects.get(image).card_def
        ),
        (Zone::Battlefield, elves_def),
        "the Image entered as a copy of the Elves"
    );
    giver_protection_v1(&mut state, giver, image, GIVER_COLORLESS_V1);
    assert_eq!(
        state.objects.get(image).zone,
        Zone::Graveyard,
        "targeted by Giver of Runes, the Image was sacrificed"
    );
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
    );
    activate_v1(&mut state, tar_pit, 0, &[]);
    settle_choosing_v1(&mut state, None);
    assert!(
        engine::object_has_type(&state, tar_pit, crate::card_def::CardType::Creature),
        "Creeping Tar Pit animated"
    );
    let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
    cast_v1(&mut state, reanimate, &[Target::Object(image)]);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    entry_choosing_v1(&mut state, image, tar_pit, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.iter().any(|item| item.source == nantuko)
    });
    let live = state.objects.get(image);
    let second = live.zone_change_count;
    assert!(
        live.zone == Zone::Battlefield && live.card_def == tar_pit_def && second > first,
        "Springheart's landfall trigger waits on the stack while the reanimated Image is a \
         copy of Tar Pit"
    );
    let entries = battlefield_entries_v1(&state, image);
    let applied = [
        entry_application_row_v1(&state, image, first),
        entry_application_row_v1(&state, image, second),
    ];
    let applied_defs = applied.map(|at| {
        serde_json::to_value(state.engine.event_history.get(at).unwrap()).unwrap()
            ["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]["card_def"]
            .as_u64()
    });
    assert!(
        entries.len() == 2
            && entries[0] < applied[0]
            && applied[0] < entries[1]
            && entries[1] < applied[1]
            && applied_defs == [Some(u64::from(elves_def)), Some(u64::from(tar_pit_def))],
        "each entry application after its own entry row: entries {entries:?}, applications \
         {applied:?}, definitions {applied_defs:?}"
    );
    settle_choosing_v1(&mut state, None);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, create_at)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    assert!(
        *create_at > applied[1] && state.objects.get(*paid).card_def == elves_def,
        "the paid copy of the Elves, created after the second entry application"
    );
    (state, [image, *paid, wasteland])
}

/// Review of PR #1173 at c1bcc9281, finding 2. `actor` casts Superior
/// Spider-Man copying Baleful Strix, the only creature card in its
/// graveyard, and responds to the reflexive exile trigger with Shallow
/// Grave, which returns the Strix; the trigger then misses it. Saheeli,
/// Sublime Artificer's -2 makes the returned Strix (an artifact) a copy of
/// Llanowar Elves until end of turn. Asserts Spider-Man's copy, the trigger
/// waiting with the Strix still in the graveyard, the Strix's return one
/// generation later and its present definition. Returns the game,
/// Spider-Man, the Strix and the Elves.
fn spider_man_strix_returned_v1(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let strix = put(&mut state, actor, "Baleful Strix", Zone::Graveyard);
    let spider = put(&mut state, actor, "Superior Spider-Man", Zone::Hand);
    let grave = put(&mut state, actor, "Shallow Grave", Zone::Hand);
    let strix_def = state.objects.get(strix).card_def;
    let in_graveyard = state.objects.get(strix).zone_change_count;
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)],
    );
    cast_v1(&mut state, spider, &[]);
    entry_choosing_v1(&mut state, spider, strix, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
            && state.objects.get(spider).zone == Zone::Battlefield
            && !state.stack.is_empty()
    });
    assert!(
        state.objects.get(spider).card_def == strix_def
            && engine::effective_name(&state, spider) == "Superior Spider-Man"
            && state.stack.iter().any(|item| item.source == spider)
            && state.objects.get(strix).zone == Zone::Graveyard,
        "Superior Spider-Man entered as a 4/4 copy of the graveyard Strix; the reflexive exile \
         trigger waits"
    );
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    cast_v1(&mut state, grave, &[]);
    settle_choosing_v1(&mut state, None);
    let live = state.objects.get(strix);
    assert_eq!(
        (live.zone, live.zone_change_count),
        (Zone::Battlefield, in_graveyard + 1),
        "Shallow Grave returned the Strix before the exile trigger resolved"
    );
    let saheeli = put(
        &mut state,
        actor,
        "Saheeli, Sublime Artificer",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, saheeli, 5);
    saheeli_copy_v1(&mut state, saheeli, strix, elves);
    assert_eq!(
        state.objects.get(spider).card_def,
        strix_def,
        "Spider-Man is still a copy of the Strix"
    );
    (state, [spider, strix, elves])
}

/// The Chariot has attacked and targeted the original Insect. The actor
/// has priority to respond before the trigger makes its copy.
fn chariot_waiting_to_copy_v1(actor: PlayerId) -> (GameState, [ObjectId; 4], u16, usize) {
    let (mut state, nantuko, insect, insect_def) = springheart_insect_v1(actor);
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(insect));
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    let insects_before = token_copies_v1(&state, actor, insect_def).len();
    let giver = put(&mut state, actor, "Giver of Runes", Zone::Battlefield);
    let chariot = put(&mut state, actor, "Esika's Chariot", Zone::Battlefield);
    let cats = [
        put(&mut state, actor, "Green Cat Token", Zone::Battlefield),
        put(&mut state, actor, "Green Cat Token", Zone::Battlefield),
    ];
    for cat in cats {
        state.objects.get_mut(cat).v4.is_token = true;
    }
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::ActivateAbility(chariot, 0));
    for cat in cats {
        match next_v1(&mut state) {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(cat)) =>
            {
                act_v1(&mut state, Action::ChooseEffectTarget(Target::Object(cat)));
            }
            other => panic!("expected the crew choice of {cat:?}, got {other:?}"),
        }
    }
    match next_v1(&mut state) {
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => act_v1(&mut state, Action::FinishEffectSelection),
        other => panic!("expected the crew to be complete, got {other:?}"),
    }
    settle_choosing_v1(&mut state, None);
    run_until_v1(
        &mut state,
        |_, decision| matches!(decision, Decision::DeclareAttackers { .. }),
        |_, _| None,
    );
    act_v1(&mut state, Action::DeclareAttackers(vec![chariot]));
    let targeted = std::cell::Cell::new(false);
    run_until_v1(
        &mut state,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                && state.stack.iter().any(|item| item.source == chariot)
        },
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(insect)) =>
            {
                targeted.set(true);
                Some(Action::ChooseTarget(Target::Object(insect)))
            }
            _ => None,
        },
    );
    assert!(
        targeted.get(),
        "the Chariot's trigger targeted the fallback Insect"
    );
    (
        state,
        [paid, chariot, insect, giver],
        insect_def,
        insects_before,
    )
}

/// Test B's genuine Chariot game (`springheart_insect_with_chariot_copy_v1`)
/// with Giver of Runes on `actor`'s battlefield: after the Chariot's attack
/// trigger targets the fallback Insect, Giver of Runes gives the crewed
/// Chariot protection from colorless in response, and both resolve, the
/// trigger copying the Insect. Returns the game, the paid copy, the
/// Chariot, the fallback Insect and Giver of Runes.
fn springheart_chariot_with_giver_v1(actor: PlayerId) -> (GameState, [ObjectId; 4]) {
    let (mut state, [paid, chariot, insect, giver], insect_def, insects_before) =
        chariot_waiting_to_copy_v1(actor);
    giver_protection_v1(&mut state, giver, chariot, GIVER_COLORLESS_V1);
    run_until_v1(
        &mut state,
        |state, decision| state.step == Step::Main2 && idle_v1(state, decision),
        |_, _| None,
    );
    assert_eq!(
        token_copies_v1(&state, actor, insect_def).len(),
        insects_before + 1,
        "the Chariot created a Green Insect token"
    );
    assert_eq!(
        token_receipts_v1(&state).len(),
        1,
        "no Springheart receipt for it"
    );
    (state, [paid, chariot, insect, giver])
}

/// Vaultborn Tyrant, owned by `owner`, dies under `actor`'s control to
/// `actor`'s Wrath of God: on `actor`'s battlefield from the start, or the
/// opponent's card returned by `actor`'s Reanimate. Its death trigger makes
/// `actor`'s artifact token copy. Asserts the receipt's producer owner and
/// controller. Returns the game and the token.
fn vaultborn_token_v1(actor: PlayerId, owner: PlayerId) -> (GameState, ObjectId) {
    let mut state = ready_v1(actor);
    let tyrant = if owner == actor {
        put(&mut state, actor, "Vaultborn Tyrant", Zone::Battlefield)
    } else {
        let tyrant = put(&mut state, owner, "Vaultborn Tyrant", Zone::Graveyard);
        let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
        cast_v1(&mut state, reanimate, &[Target::Object(tyrant)]);
        settle_choosing_v1(&mut state, None);
        tyrant
    };
    let live = state.objects.get(tyrant);
    assert_eq!(
        (live.zone, live.owner, live.controller),
        (Zone::Battlefield, owner, actor),
        "Vaultborn Tyrant on the battlefield under the actor"
    );
    let wrath = put(&mut state, actor, "Wrath of God", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::W, 2), (ManaColor::C, 2)]);
    cast_v1(&mut state, wrath, &[]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(state.objects.get(tyrant).zone, Zone::Graveyard);
    let tyrant_def = state.objects.get(tyrant).card_def;
    let token = state.players[actor.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| {
            state.objects.get(object).v4.is_token
                && state.objects.get(object).card_def == tyrant_def
        })
        .expect("Vaultborn Tyrant's artifact token copy");
    let producer = token_receipt_json_v1(&state, token)["producer"].clone();
    let index = |player: PlayerId| Some(u64::try_from(player.index()).unwrap());
    assert!(
        producer["owner"].as_u64() == index(owner)
            && producer["controller"].as_u64() == index(actor),
        "the receipt's producer owner and controller: {producer}"
    );
    (state, token)
}

/// The main line of round 7's item 2
/// (`flat_v9_springheart_round7_copy_definition_evidence`), for finding 7
/// of the review at c1bcc9281: the fallback Insect, Nantuko bestowed on it
/// and the next turn's paid copy of it (the earlier paid Insect); Lightning
/// Bolt kills the fallback Insect and Aether Spellbomb returns Nantuko;
/// Superior Spider-Man enters as a copy of Phantasmal Image from the
/// graveyard and Nantuko is cast bestowed on it. A turn later the paid
/// landfall copy of it enters as a Phantasmal Image token and copies the
/// earlier paid Insect; `actor` gains life and Ocelot Pride, with the city's
/// blessing, copies that token at the end step. Returns the game (`actor`'s
/// next main phase), the earlier paid Insect and the Image token.
fn image_token_pride_v1(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let image_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE).unwrap();
    let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
    let nantuko = state.players[actor.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| state.objects.get(object).name == "Springheart Nantuko")
        .expect("Nantuko bestowed on the fallback Insect");
    put(&mut state, actor, "Ocelot Pride", Zone::Battlefield);
    for _ in 0..6 {
        put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    }
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, earlier, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let earlier = *earlier;
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    cast_v1(&mut state, bolt, &[Target::Object(insects[0])]);
    settle_choosing_v1(&mut state, None);
    let bomb = put(&mut state, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    activate_v1(&mut state, bomb, 0, &[Target::Object(nantuko)]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(
        state.objects.get(nantuko).zone,
        Zone::Hand,
        "Nantuko returned"
    );
    let image_card = put(&mut state, actor, "Phantasmal Image", Zone::Graveyard);
    let spider = put(&mut state, actor, "Superior Spider-Man", Zone::Hand);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)],
    );
    cast_v1(&mut state, spider, &[]);
    entry_choosing_v1(&mut state, spider, image_card, idle_v1);
    assert!(
        state.objects.get(spider).card_def == image_def
            && engine::effective_name(&state, spider) == "Superior Spider-Man",
        "Superior Spider-Man entered as a 4/4 copy of the graveyard Image"
    );
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(spider));
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(spider),
        "Nantuko bestowed on Superior Spider-Man"
    );
    next_turn_landfall_image_choosing_v1(&mut state, actor, earlier);
    let receipts = token_receipts_v1(&state);
    let [_, (receipt_at, token, create_at)] = receipts.as_slice() else {
        panic!("two paid copies: {receipts:?}");
    };
    let (receipt_at, token, create_at) = (*receipt_at, *token, *create_at);
    let entry_at = entry_application_row_v1(&state, token, 0);
    assert!(
        create_at < receipt_at
            && receipt_at < entry_at
            && token_receipt_json_v1(&state, token)["values"]["card_def"].as_u64()
                == Some(u64::from(image_def))
            && state.objects.get(token).card_def == insect_def,
        "the Image token's creation, receipt (as the Image), then its entry application"
    );
    let upkeep = (0..create_at)
        .rev()
        .find(|&at| {
            matches!(
                state.engine.event_history.get(at),
                Some(CommittedEvent::UpkeepBegan { .. })
            )
        })
        .expect("the turn's upkeep");
    crate::event::propose_and_commit(&mut state, crate::event::ProposedEvent::life_gain(actor, 1));
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let cat_def = crate::card_def::card_id_by_name("Cat Token").unwrap();
    let made: Vec<(usize, u16)> = (upkeep..state.engine.event_history.len())
        .filter_map(|at| match state.engine.event_history.get(at) {
            Some(CommittedEvent::CreateToken {
                token_def,
                controller,
                ..
            }) if *controller == actor => Some((at, *token_def)),
            _ => None,
        })
        .collect();
    let cat_at = made
        .iter()
        .find(|&&(_, def)| def == cat_def)
        .map(|&(at, _)| at);
    let insect_rows: Vec<usize> = made
        .iter()
        .filter(|&&(_, def)| def == insect_def)
        .map(|&(at, _)| at)
        .collect();
    assert!(
        cat_at.is_some_and(|cat| insect_rows.len() == 1 && insect_rows[0] > cat),
        "Ocelot Pride's Cat, then its one Green Insect copy of the Image token: {made:?}"
    );
    (state, earlier, token)
}

/// Review of PR #1173 at c1bcc9281 (rulings 887-903), the Eternal findings;
/// finding 3 is `flat_v9_round8_popular_fractured_identity_grant`. In
/// execution order:
/// - Finding 1 (1 to 6): in `springheart_image_tar_pit_v1`'s game the
///   Image entered first as Llanowar Elves, then as the animated Tar Pit,
///   and Springheart paid on that landfall. While the Image is still a Tar
///   Pit, the Metamorph copying the paid copy holds; an unexplained Green
///   Insect token then created for `actor` is refused (the Image's earlier
///   nonland entry gives no landfall, whatever its later definition). On
///   the opponent's next turn its Wasteland targets the Image, which is
///   sacrificed back to its printing, with no further landfall; on
///   `actor`'s next turn the Metamorph copy holds, also under B21; with the
///   Image's later entry application naming its departed generation, or
///   naming Llanowar Elves, it is refused.
/// - Finding 2 (7 to 10): Superior Spider-Man copied the graveyard Baleful
///   Strix, which Shallow Grave returned in response to the reflexive exile
///   and Saheeli made a copy of Llanowar Elves: the Metamorph copying
///   Spider-Man holds; Spider-Man's entry application naming the Strix's
///   returned generation, naming Llanowar Elves (the donor's present
///   definition), or naming the battlefield Elves as its donor, is refused.
/// - Finding 4 (11, 12): four landfalls (one fallback, two paid copies, the
///   fourth trigger pending), the Metamorph copying the first paid copy:
///   holds; the second paid receipt's producer controller alone set to the
///   opponent, its creation still the actor's, is refused despite the spare
///   capacity.
/// - Finding 5 (13 to 15): Esika's Chariot copied the fallback Insect while
///   Giver of Runes protected the Chariot in response: holds, also under
///   B21; the Chariot trigger's target row moved under Giver's identity,
///   whose final target is the Chariot, is refused.
/// - Finding 6 (16 to 19): Vaultborn Tyrant's death copy holds; its
///   receipt's producer owner the opponent is refused. The opponent's
///   Tyrant, reanimated by `actor`, dies: the copy holds (owner and
///   controller differ); its producer owner set to `actor`, the controller,
///   is refused.
/// - Finding 7 (20 to 22): Ocelot Pride copied the Image token that entered
///   copying the earlier paid Insect: holds; the token's entry application
///   with one copied end-step sacrifice, or with the Nightmare flag, neither
///   installed nor recorded natively, is refused.
///
/// Every check runs and prints its verdict (twenty-two); the test fails at
/// the end on any wrong one.
#[test]
fn flat_v9_round8_eternal_copy_evidence() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let elves_def = card("Llanowar Elves");
    let insect_def = card(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN);
    let image_def = card(crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE);
    let row_where = |game: &GameState, test: &dyn Fn(&serde_json::Value) -> bool| {
        (0..game.engine.event_history.len())
            .find(|&at| {
                test(&serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap())
            })
            .expect("the evidence row")
    };

    // Finding 1: a land copied on entry, then lost.
    let (standing, [image, paid, wasteland]) = springheart_image_tar_pit_v1(actor);
    let unexplained: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    finished_verdicts_v1(
        &mut wrong,
        "finding 1: the Image entered as Llanowar Elves, then as the animated Tar Pit, still a land",
        &reanimated_v1(&standing, actor, paid),
        &[(
            "an unexplained Green Insect token for the actor after the Metamorph's entry",
            unexplained,
        )],
    );
    let second = standing.objects.get(image).zone_change_count;
    let mut left = standing.clone();
    let turn = left.turn;
    run_until_v1(
        &mut left,
        |state, decision| {
            state.active_player == actor.opponent()
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    activate_v1(&mut left, wasteland, 0, &[Target::Object(image)]);
    settle_choosing_v1(&mut left, None);
    let live = left.objects.get(image);
    assert_eq!(
        (live.zone, live.zone_change_count, live.card_def),
        (Zone::Graveyard, second + 1, image_def),
        "the opponent's Wasteland targeted the Image: sacrificed, back to its printing"
    );
    run_until_v1(
        &mut left,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let later_entry = entry_application_row_v1(&left, image, second);
    let departed_generation: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, later_entry, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"]
                ["zone_change_count"] = (second + 1).into();
        })
    };
    let as_elves: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, later_entry, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]["card_def"] =
                elves_def.into();
        })
    };
    let finished = reanimated_v1(&left, actor, paid);
    let label = "finding 1: the Image entered as the animated Tar Pit, then the opponent's \
                 Wasteland made it leave";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            (
                "the Image's later entry application naming its departed generation",
                departed_generation,
            ),
            (
                "the Image's later entry application naming Llanowar Elves",
                as_elves,
            ),
        ],
    );
    finished_b21_verdict_v1(&mut wrong, label, actor, &finished);

    // Finding 2: Superior Spider-Man's historical graveyard donor.
    let (returned, [spider, strix, elves]) = spider_man_strix_returned_v1(actor);
    let spider_entry = entry_application_row_v1(
        &returned,
        spider,
        returned.objects.get(spider).zone_change_count,
    );
    let donor_generation =
        serde_json::to_value(returned.engine.event_history.get(spider_entry).unwrap()).unwrap()
            ["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["donor"]["zone_change_count"]
            .as_u64()
            .expect("the donor's generation");
    assert_eq!(
        donor_generation + 1,
        u64::from(returned.objects.get(strix).zone_change_count),
        "the donor's graveyard generation, then the Strix's return"
    );
    let returned_generation: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, spider_entry, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["donor"]
                ["zone_change_count"] = (donor_generation + 1).into();
        })
    };
    let present_definition: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, spider_entry, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]["card_def"] =
                elves_def.into();
        })
    };
    let battlefield_donor: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let donor = live_link_v1(game, elves);
        with_history_row_v1(game, spider_entry, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["donor"] =
                serde_json::to_value(donor).unwrap();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "finding 2: Superior Spider-Man copied the graveyard Strix, which Shallow Grave returned \
         and Saheeli made a copy of Llanowar Elves",
        &reanimated_v1(&returned, actor, spider),
        &[
            (
                "Spider-Man's entry application naming the Strix's returned generation",
                returned_generation,
            ),
            (
                "Spider-Man's entry application naming Llanowar Elves, the donor's present \
                 definition",
                present_definition,
            ),
            (
                "Spider-Man's entry application naming the battlefield Llanowar Elves as its \
                 donor",
                battlefield_donor,
            ),
        ],
    );

    // Finding 4: an unselected receipt's controller, with spare capacity.
    let (mut pending, _, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut pending, actor);
    next_turn_landfall_v1(&mut pending, actor);
    let receipts = token_receipts_v1(&pending);
    assert_eq!(receipts.len(), 2, "two paid copies: {receipts:?}");
    reanimate_metamorph_copying_v1(&mut pending, actor, receipts[0].1);
    next_turn_landfall_pending_v1(&mut pending, actor);
    let forests = pending
        .engine
        .event_history
        .iter()
        .filter(|event| {
            matches!(event, CommittedEvent::ZoneChange { object, to: Zone::Battlefield, .. }
                if pending.objects.get(*object).name == "Forest")
        })
        .count();
    assert!(
        forests == 4
            && matches!(
                pending.engine.event_history.get(receipts[1].2),
                Some(CommittedEvent::CreateToken { controller, .. }) if *controller == actor
            ),
        "four landfalls for three outcomes; the second paid copy created for the actor"
    );
    let label = "finding 4: four landfalls, the Metamorph copying the first paid copy, the fourth \
                 trigger pending";
    verdict_v1(&mut wrong, &format!("{label}: genuine"), &pending, false);
    verdict_v1(
        &mut wrong,
        &format!("{label}: the second paid receipt's producer controller the opponent"),
        &with_receipt_part_field_v1(
            &pending,
            receipts[1].1,
            ("producer", "controller"),
            serde_json::json!(1),
        ),
        true,
    );

    // Finding 5: a Chariot identity whose final target is not a token.
    let (giver_game, [paid, chariot, insect, _]) = springheart_chariot_with_giver_v1(actor);
    let attack = row_where(&giver_game, &|row| {
        row["DeclaredAttacker"]["source"].as_u64() == Some(u64::from(chariot.0))
    });
    let marker = targeted_after_v1(&giver_game, attack, insect);
    let protected = targeted_after_v1(&giver_game, attack, chariot);
    let giver_identity = match giver_game.engine.event_history.get(protected) {
        Some(CommittedEvent::Targeted {
            targeting_stack_item,
            ..
        }) => *targeting_stack_item,
        other => panic!("Giver's target row: {other:?}"),
    };
    let copied_at = (marker..giver_game.engine.event_history.len())
        .find(|&at| {
            matches!(
                giver_game.engine.event_history.get(at),
                Some(CommittedEvent::CreateToken { token_def, controller, .. })
                    if *token_def == insect_def && *controller == actor
            )
        })
        .expect("the Chariot's copy");
    assert!(
        attack < marker && marker < protected && protected < copied_at,
        "the attack, the Chariot trigger's target row, Giver's naming the Chariot, then the copy"
    );
    let under_giver: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["targeting_stack_item"] = giver_identity.0.into();
        })
    };
    let finished = reanimated_v1(&giver_game, actor, paid);
    let label = "finding 5: Esika's Chariot copied the fallback Insect, Giver of Runes protecting \
                 the Chariot in response";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[(
            "the Chariot trigger's target row under Giver's identity",
            under_giver,
        )],
    );
    finished_b21_verdict_v1(&mut wrong, label, actor, &finished);

    // Finding 6: Vaultborn Tyrant's producer owner.
    let (owned, token) = vaultborn_token_v1(actor, actor);
    let other_owner: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(game, token, ("producer", "owner"), serde_json::json!(1))
    };
    finished_verdicts_v1(
        &mut wrong,
        "finding 6: Vaultborn Tyrant's death copy",
        &reanimated_v1(&owned, actor, token),
        &[("the receipt's producer owner the opponent", other_owner)],
    );
    let (borrowed, token) = vaultborn_token_v1(actor, actor.opponent());
    let controller_owner: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(game, token, ("producer", "owner"), serde_json::json!(0))
    };
    finished_verdicts_v1(
        &mut wrong,
        "finding 6: the opponent's Vaultborn Tyrant, reanimated by the actor, died",
        &reanimated_v1(&borrowed, actor, token),
        &[(
            "the receipt's producer owner the actor, its controller",
            controller_owner,
        )],
    );

    // Finding 7: the Image token's recorded entry ability values.
    let (pride_game, earlier, token) = image_token_pride_v1(actor);
    let entry_at = entry_application_row_v1(&pride_game, token, 0);
    let live = pride_game.objects.get(token);
    assert!(
        live.v4.copied_end_step_sacrifices_v1 == 0
            && !live.v4.copied_nightmare_v1
            && !pride_game.engine.event_history.iter().any(|event| {
                matches!(event, CommittedEvent::CopiedTokenAbilitiesEnteredV1 { source, .. }
                    if source.source == token)
            }),
        "the Image token installed no copied end-step sacrifice or Nightmare flag, and no native \
         receipt names it"
    );
    let one_sacrifice: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, entry_at, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]
                ["copied_end_step_sacrifices_v1"] = serde_json::json!(1);
        })
    };
    let nightmare: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, entry_at, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]
                ["copied_nightmare_v1"] = serde_json::json!(true);
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "finding 7: Ocelot Pride copied the Image token that entered copying the earlier paid \
         Insect",
        &reanimated_v1(&pride_game, actor, earlier),
        &[
            (
                "the Image token's entry application with one copied end-step sacrifice",
                one_sacrifice,
            ),
            (
                "the Image token's entry application with the Nightmare flag",
                nightmare,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The Metamorph's retained copy record naming `copied`: its history
/// position, its entry's position, the copied generation and the entrant.
fn madness_copy_record_v1(
    game: &GameState,
    copied: ObjectId,
) -> Option<(usize, usize, u32, ObjectId)> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;

    game.engine
        .event_history
        .iter()
        .enumerate()
        .find_map(|(at, event)| match event {
            CommittedEvent::MeddlingMageEntryV1 { journal } => match journal.as_ref() {
                JournalV1::MetamorphCopied {
                    entry_history_index,
                    entrant,
                    copy,
                } if copy.copied.source == copied => Some((
                    at,
                    *entry_history_index,
                    copy.copied.zone_change_count,
                    entrant.source,
                )),
                _ => None,
            },
            _ => None,
        })
}

/// The zone change rows of `object` from history position `start` on.
fn zone_changes_of_v1(game: &GameState, object: ObjectId, start: usize) -> Vec<(Zone, Zone)> {
    game.engine
        .event_history
        .iter()
        .skip(start)
        .filter_map(|event| match event {
            CommittedEvent::ZoneChange {
                object: moved,
                from,
                to,
                ..
            } if *moved == object => Some((*from, *to)),
            _ => None,
        })
        .collect()
}

/// The `SpellCast` rows of `object` from history position `start` on.
fn casts_of_v1(game: &GameState, object: ObjectId, start: usize) -> usize {
    game.engine
        .event_history
        .iter()
        .skip(start)
        .filter(
            |event| matches!(event, CommittedEvent::SpellCast { spell, .. } if *spell == object),
        )
        .count()
}

/// The `PaidCostCardCastAbortedV1` and the `HarvesterCastReversedV1` rows
/// naming `object`.
fn reversal_rows_v1(game: &GameState, object: ObjectId) -> (usize, usize) {
    let rows = |paid: bool| {
        game.engine
            .event_history
            .iter()
            .filter(|event| match event {
                CommittedEvent::PaidCostCardCastAbortedV1 { restored } => {
                    paid && restored.object == object
                }
                CommittedEvent::HarvesterCastReversedV1 { restored, .. } => {
                    !paid && restored.object == object
                }
                _ => false,
            })
            .count()
    };
    (rows(true), rows(false))
}

/// What else would make an aborted cast of `object` record its moves
/// (`engine::record_paid_cost_card_cast_abort_v1`, Harvester's reversal):
/// a stack payment naming it, a copy-producer publication from it, a
/// Harvester graveyard entry of it.
fn abort_gates_v1(game: &GameState, object: ObjectId) -> [bool; 3] {
    let history = &game.engine.event_history;
    [
        game.stack.iter().any(|item| {
            item.v4
                .paid_cost_refs
                .iter()
                .any(|card| card.object == object)
        }),
        history.iter().any(|event| {
            matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                if publication.source.source == object)
        }),
        history.iter().any(|event| {
            matches!(event, CommittedEvent::HarvesterGraveyardEntryV1 { entry }
                if entry.card.object == object)
        }),
    ]
}

/// A decision's debug text, cut to 160 characters.
fn decision_text_v1(decision: &Decision) -> String {
    format!("{decision:?}").chars().take(160).collect()
}

/// Prints, at `moment`, the Imp's zone and generation, its incarnation
/// rewound to the copy's entry `entry` (from the row after it, as
/// `copied_incarnation_at_entry` scans), the retained check, the copied
/// token ability check, the entry checkpoint and both kinds of reversal
/// rows naming the Imp. Returns the retained check.
fn madness_reading_v1(
    game: &GameState,
    imp: ObjectId,
    entry: Option<usize>,
    moment: &str,
) -> Result<(), String> {
    let retained = crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained(game);
    let abilities = crate::event::validate_copied_token_abilities_v1(game);
    let checkpoint = crate::linked_aura_operation_v1::entry_checkpoint_in_flight_v1(game);
    let rewound = entry.map(|entry| crate::copy_entry_v1::zone_and_zcc_from(game, imp, entry + 1));
    let (paid, harvester) = reversal_rows_v1(game, imp);
    let live = game.objects.get(imp);
    println!(
        "{moment}: the Imp {:?} at generation {}, rewound to the copy's entry {rewound:?}, \
         retained check {retained:?}, copied token abilities {abilities:?}, entry checkpoint in \
         flight {checkpoint}, PaidCostCardCastAbortedV1 rows {paid}, HarvesterCastReversedV1 \
         rows {harvester}",
        live.zone, live.zone_change_count
    );
    retained
}

/// Rulings 987-998: `actor`'s Kitchen Imp `imp`, on the battlefield, is
/// returned to hand by Aether Spellbomb; Faithless Looting resolves and
/// `actor` discards the Imp and a Forest, so Madness exiles the Imp, and
/// play goes on to the issued offer. With `black`, one {B} floats from
/// before Looting is cast. Each move is asserted with its generation and
/// zone change row, and so are the offer and the absence of a stack
/// payment, copy-producer publication, Harvester entry or reversal row
/// naming the Imp. Returns the exiled generation and the history length at
/// the offer.
fn kitchen_imp_madness_offer_v1(
    game: &mut GameState,
    actor: PlayerId,
    imp: ObjectId,
    black: bool,
) -> (u32, usize) {
    let start = game.objects.get(imp).zone_change_count;
    assert_eq!(
        game.objects.get(imp).zone,
        Zone::Battlefield,
        "the Imp on the battlefield"
    );
    let bomb = put(game, actor, "Aether Spellbomb", Zone::Battlefield);
    add_mana_v1(game, actor, &[(ManaColor::U, 1)]);
    let bounced_from = game.engine.event_history.len();
    activate_v1(game, bomb, 0, &[Target::Object(imp)]);
    settle_choosing_v1(game, None);
    let live = game.objects.get(imp);
    let bounced = zone_changes_of_v1(game, imp, bounced_from);
    assert!(
        (live.zone, live.zone_change_count) == (Zone::Hand, start + 1)
            && bounced == [(Zone::Battlefield, Zone::Hand)],
        "Aether Spellbomb returned the Imp to hand once: {:?} at {}, rows {bounced:?}",
        live.zone,
        live.zone_change_count
    );
    if black {
        add_mana_v1(game, actor, &[(ManaColor::B, 1)]);
    }
    let looting = put(game, actor, "Faithless Looting", Zone::Hand);
    add_mana_v1(game, actor, &[(ManaColor::R, 1)]);
    let discarded_from = game.engine.event_history.len();
    cast_v1(game, looting, &[]);
    let discarded = std::cell::Cell::new(false);
    run_until_v1(
        game,
        |_, decision| matches!(decision, Decision::ChooseMadnessCast { .. }),
        |_, decision| match decision {
            Decision::Discard {
                player,
                count: 2,
                choices,
            } if *player == actor && choices.contains(&imp) => {
                let other = choices.iter().copied().find(|&card| card != imp)?;
                discarded.set(true);
                Some(Action::Discard(vec![imp, other]))
            }
            _ => None,
        },
    );
    let offer = next_v1(game);
    let live = game.objects.get(imp);
    let exiled = live.zone_change_count;
    let moved = zone_changes_of_v1(game, imp, discarded_from);
    assert!(
        discarded.get()
            && matches!(&offer, Decision::ChooseMadnessCast { player, card }
                if *player == actor && *card == imp)
            && live.zone == Zone::Exile
            && exiled == start + 2
            && moved == [(Zone::Hand, Zone::Exile)]
            && game.stack.last().is_some_and(|item| {
                item.kind == crate::state::StackItemKind::MadnessOffer && item.source == imp
            }),
        "Looting's resolution discarded the Imp, Madness exiled it and its offer was issued: \
         {offer:?}, the Imp {:?} at {exiled}, rows {moved:?}",
        live.zone
    );
    assert_eq!(
        abort_gates_v1(game, imp),
        [false; 3],
        "no stack payment, copy-producer publication or Harvester entry names the Imp"
    );
    assert_eq!(
        reversal_rows_v1(game, imp),
        (0, 0),
        "no reversal row names the Imp"
    );
    (exiled, game.engine.event_history.len())
}

/// `continued_v1` with a failed play classified: a retained refusal of the
/// game as it then stood is named as one, never as a setup failure.
fn madness_continued_v1(
    state: &GameState,
    play: impl FnOnce(&mut GameState) -> Result<(), String>,
) -> Result<GameState, String> {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let mut game = state.clone();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| play(&mut game))) {
        Ok(Ok(())) => Ok(game),
        Ok(Err(reason)) => Err(reason),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            Err(match (validate_retained(&game), game.engine.halted) {
                (Err(error), halt) => format!(
                    "refused during the continuation ({error}; engine halt {halt:?}; {first})"
                ),
                (Ok(()), Some(halt)) => {
                    format!("halted with the retained check holding ({halt:?}; {first})")
                }
                (Ok(()), None) => format!("setup failure, not a refusal: {first}"),
            })
        }
    }
}

/// Rulings 987-998, the unfunded attempt on a clone of `state`: at the
/// issued offer, with no mana in `actor`'s pool and no land, `actor`
/// accepts and the engine itself aborts the announced cast. Read at the
/// offer, while the cast is pending and at the first return after the
/// abort (the driver's own decision), then the driver's next decision. The
/// outcome is "held", "refused at the first return after the abort (...)",
/// a driver halt with the retained check holding, or an earlier refusal or
/// setup failure under its own name, never classed as this refusal.
fn unfunded_madness_outcome_v1(
    state: &GameState,
    actor: PlayerId,
    imp: ObjectId,
    entry: Option<usize>,
    what: &str,
) -> String {
    unfunded_madness_attempt_v1(state, actor, imp, entry, what).0
}

/// `unfunded_madness_outcome_v1`'s outcome, and, once the engine's own
/// abort was confirmed, the game as the driver's next decision left it,
/// with the history length at the offer and the exiled generation (rulings
/// 1017-1028).
fn unfunded_madness_attempt_v1(
    state: &GameState,
    actor: PlayerId,
    imp: ObjectId,
    entry: Option<usize>,
    what: &str,
) -> (String, Option<(GameState, usize, u32)>) {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let mut game = state.clone();
    let stage = std::cell::Cell::new("the setup to the offer");
    let reached = std::cell::Cell::new(None::<(usize, u32)>);
    let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<String, String> {
            let (exiled, offer_at) = kitchen_imp_madness_offer_v1(&mut game, actor, imp, false);
            let player = &game.players[actor.index()];
            let land = player.battlefield.iter().any(|&id| {
                crate::card_def::CARD_DEFS[usize::from(game.objects.get(id).card_def)]
                    .has_type(crate::card_def::CardType::Land)
            });
            if player.mana_pool != [0; 6] || land {
                return Err(format!(
                    "setup failure: mana could be available: pool {:?}, a land {land}",
                    player.mana_pool
                ));
            }
            stage.set("the offer");
            madness_reading_v1(&game, imp, entry, &format!("{what}: at the issued offer"))
                .map_err(|error| format!("earlier refusal at the offer ({error})"))?;
            stage.set("the accept");
            act_v1(&mut game, Action::ChooseMadnessCast(true));
            let live = game.objects.get(imp);
            let origin = live
                .v4
                .spell_cast_origin
                .as_ref()
                .map(|origin| (origin.origin_zone, origin.origin_zone_change_count));
            let announced = game
                .engine
                .pending_cast
                .as_ref()
                .is_some_and(|pending| pending.spell == imp)
                && (live.zone, live.zone_change_count) == (Zone::Stack, exiled + 1)
                && origin == Some((Zone::Exile, exiled));
            if !announced {
                return Err(format!(
                    "setup failure: the accept announced no pending Madness cast: {:?} at {}, \
                     origin {origin:?}",
                    live.zone, live.zone_change_count
                ));
            }
            madness_reading_v1(
                &game,
                imp,
                entry,
                &format!("{what}: the announced cast pending"),
            )
            .map_err(|error| format!("earlier refusal while the cast was pending ({error})"))?;
            stage.set("the first return after the accept");
            let first = engine::advance_until_decision(&mut game);
            let live = game.objects.get(imp);
            let (zone, generation) = (live.zone, live.zone_change_count);
            let moved = zone_changes_of_v1(&game, imp, offer_at);
            let casts = casts_of_v1(&game, imp, offer_at);
            let pending = game.engine.pending_cast.is_some();
            println!(
                "{what}: the first return after the accept: {}, engine halt {:?}, pending cast \
                 {pending}, the Imp {zone:?} at generation {generation} (exiled at {exiled}), its \
                 zone change rows since the offer {moved:?}, its casts {casts}",
                decision_text_v1(&first),
                game.engine.halted
            );
            if (zone, generation) != (Zone::Graveyard, exiled + 2)
                || pending
                || !moved.is_empty()
                || casts != 0
            {
                return Err(format!(
                    "setup failure: no engine abort of the announced cast: {zone:?} at \
                     {generation}, rows {moved:?}, casts {casts}, {}",
                    decision_text_v1(&first)
                ));
            }
            reached.set(Some((offer_at, exiled)));
            let retained = madness_reading_v1(
                &game,
                imp,
                entry,
                &format!("{what}: the first return after the abort"),
            );
            stage.set("the driver's next decision");
            let next = (!matches!(first, Decision::Halted { .. }))
                .then(|| engine::advance_until_decision(&mut game));
            let next_text = next.as_ref().map_or_else(
                || "none (the first return halted)".to_string(),
                decision_text_v1,
            );
            println!(
                "{what}: the driver's next decision: {next_text}, engine halt {:?}",
                game.engine.halted
            );
            let driver = format!("driver: {} then {next_text}", decision_text_v1(&first));
            let halted = matches!(first, Decision::Halted { .. })
                || matches!(next, Some(Decision::Halted { .. }));
            Ok(match retained {
                Err(error) => {
                    format!("refused at the first return after the abort ({error}); {driver}")
                }
                Ok(()) if halted => {
                    format!("driver halt after the abort, the retained check holding; {driver}")
                }
                Ok(()) => "held".to_string(),
            })
        },
    ));
    let outcome = match played {
        Ok(Ok(outcome)) | Ok(Err(outcome)) => outcome,
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            match validate_retained(&game) {
                Err(error) => format!("earlier refusal during {} ({error}; {first})", stage.get()),
                Ok(()) => format!("setup failure during {}: {first}", stage.get()),
            }
        }
    };
    let aborted = reached
        .get()
        .map(|(offer_at, exiled)| (game, offer_at, exiled));
    (outcome, aborted)
}

/// Records `outcome` against the expectation that the game holds,
/// printing it.
fn madness_verdict_v1(wrong: &mut Vec<String>, label: &str, outcome: &str) {
    let right = outcome == "held";
    let line = format!(
        "{} {label}: expected held, {outcome}",
        if right { "ok" } else { "WRONG" }
    );
    println!("{line}");
    if !right {
        wrong.push(line);
    }
}

/// The B21 verdict on a finished Eternal game: rebuilt under B21's seeds 1
/// to 3 and a full reversal of every stack identity it names, it keeps
/// passing `validate_retained` and each rebuilt session offers the live
/// menu (the body of `assert_relabeled_game_holds_v1`, a popular-only round
/// 8 fixture left unchanged). A wrong "not reached" names why there is no
/// finished game.
fn madness_b21_verdict_v1(
    wrong: &mut Vec<String>,
    label: &str,
    actor: PlayerId,
    finished: &Result<GameState, String>,
) {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let state = match finished {
        Ok(state) => state,
        Err(reason) => {
            let line = format!("WRONG {label}: B21 not reached: {reason}");
            println!("{line}");
            wrong.push(line);
            return;
        }
    };
    b21_verdict_v1(wrong, label, || {
        validate_retained(state).unwrap_or_else(|error| panic!("{label}: live: {error}"));
        let run = RunV1::new(label.into(), actor, state.clone());
        let ids: Vec<u64> = renumbering_v1(state, 1).1.into_keys().collect();
        assert!(ids.len() > 1, "{label}: {ids:?}");
        let reversal: std::collections::BTreeMap<u64, u64> =
            ids.iter().copied().zip(ids.iter().rev().copied()).collect();
        for (seed, full_reversal) in [(1, false), (2, false), (3, false), (1, true)] {
            let (objects, mut stack_items) = renumbering_v1(state, seed);
            if full_reversal {
                stack_items = reversal.clone();
            }
            let label = format!("{label}, seed {seed}, full reversal {full_reversal}");
            let renumbered = relabeled_state_v1(state, &objects, &stack_items);
            validate_retained(&renumbered).unwrap_or_else(|error| panic!("{label}: {error}"));
            let rebuilt = relabeled_session_v1(&run.session, &objects, &stack_items);
            let menu = rebuilt
                .diagnostic_current_action_semantics()
                .unwrap_or_else(|| panic!("{label}: {:?}", rebuilt.current_response()));
            assert_eq!(
                menu_rows_v1(&menu, None),
                menu_rows_v1(&run.menu(), Some(&objects)),
                "{label}"
            );
        }
    });
}

/// Rulings 987-998 (round 8 follow-up on ce28b344f): a legal Kitchen Imp
/// Madness attempt after a Phyrexian Metamorph copied the original Imp.
/// Kitchen Imp (Madness {B}) is a fully implemented Eternal card outside
/// the signed Cube list. `actor`'s Imp is on the battlefield and the
/// reanimated Metamorph enters as a copy of it. Then
/// (`kitchen_imp_madness_offer_v1`) Aether Spellbomb returns the original
/// Imp to hand, Faithless Looting resolves and `actor` discards the Imp and
/// a Forest, so Madness exiles the Imp and the engine issues its real offer
/// (`Decision::ChooseMadnessCast`). In execution order:
/// - Madness 1: the Metamorph copying the Imp holds.
/// - Madness 2 to 4: `actor` declines and the Imp goes from exile to the
///   graveyard with its zone change row, one generation after exile.
///   Holds (2); with the retained copy's prepared and final rows naming
///   the Imp two generations later, refused (3); under B21, holds (4).
/// - Madness 5: with one {B} floating from before Looting was cast,
///   `actor` accepts, pays and the Imp resolves to the battlefield: holds.
/// - Madness 6: the unfunded attempt of 7 on an Imp no Metamorph copied (no
///   retained reference): holds, and the driver goes on.
/// - Madness 7: with no mana and no land, `actor` accepts and the engine
///   itself aborts the announced cast; the Imp reaches the graveyard two
///   generations after exile, with no zone change row, cast or reversal
///   row. Read at the offer, while the cast is pending and at the first
///   return after the abort, then the driver's next decision. Expected to
///   hold; a refusal there is reported as "refused at the first return
///   after the abort", an earlier refusal or a setup failure under its
///   own name.
///
/// Every check runs and prints its verdict (seven); the test fails at the
/// end on any wrong one.
#[test]
fn flat_v9_round8_madness_retained_copy() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let imp_def = crate::card_def::card_id_by_name("Kitchen Imp").unwrap();
    let mut base = ready_v1(actor);
    let imp = put(&mut base, actor, "Kitchen Imp", Zone::Battlefield);
    let copied_generation = base.objects.get(imp).zone_change_count;

    // Madness 1: the earlier successful game.
    let copied = reanimated_v1(&base, actor, imp).and_then(|game| {
        match madness_copy_record_v1(&game, imp) {
            Some((_, _, generation, metamorph))
                if generation == copied_generation
                    && game.objects.get(metamorph).card_def == imp_def
                    && game.objects.get(metamorph).zone == Zone::Battlefield =>
            {
                Ok(game)
            }
            other => Err(format!(
                "setup failure: no retained Metamorph copy of the Imp at generation \
                 {copied_generation}: {other:?}"
            )),
        }
    });
    finished_verdicts_v1(
        &mut wrong,
        "madness 1: the reanimated Metamorph copying the actor's Kitchen Imp",
        &copied,
        &[],
    );
    let entry = copied
        .as_ref()
        .ok()
        .and_then(|game| madness_copy_record_v1(game, imp))
        .map(|(_, entry, _, _)| entry);

    // Madness 2 to 4: the declined offer.
    let declined = match &copied {
        Ok(game) => madness_continued_v1(game, |game| {
            let (exiled, offer_at) = kitchen_imp_madness_offer_v1(game, actor, imp, false);
            act_v1(game, Action::ChooseMadnessCast(false));
            settle_choosing_v1(game, None);
            let live = game.objects.get(imp);
            let moved = zone_changes_of_v1(game, imp, offer_at);
            if (live.zone, live.zone_change_count) != (Zone::Graveyard, exiled + 1)
                || moved != [(Zone::Exile, Zone::Graveyard)]
                || reversal_rows_v1(game, imp) != (0, 0)
            {
                return Err(format!(
                    "setup failure: the decline did not move the Imp from exile to the \
                     graveyard once: {:?} at {} (exiled at {exiled}), rows {moved:?}",
                    live.zone, live.zone_change_count
                ));
            }
            let _ = madness_reading_v1(game, imp, entry, "madness 2: after the decline");
            Ok(())
        }),
        Err(reason) => Err(format!("the earlier game was not reached: {reason}")),
    };
    let later = copied_generation + 2;
    let retained_later: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let (row, _, _, _) = madness_copy_record_v1(game, imp).expect("the retained copy");
        let prepared = serde_json::to_value(game.engine.event_history.get(row).unwrap()).unwrap()
            ["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["prepared_at"]
            .as_u64();
        let mut altered = with_history_row_v1(game, row, |final_row| {
            final_row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["copied"]
                ["zone_change_count"] = later.into();
        });
        if let Some(prepared) = prepared {
            altered = with_history_row_v1(&altered, prepared as usize, |prepared_row| {
                prepared_row["MeddlingMageEntryV1"]["journal"]["NoncastCopyPrepared"]["copy"]
                    ["copied"]["zone_change_count"] = later.into();
            });
        }
        altered
    };
    finished_verdicts_v1(
        &mut wrong,
        "madness 2: the actor declined the offer, the Imp put from exile into the graveyard",
        &declined,
        &[(
            "the retained copy's prepared and final rows naming the Imp two generations later",
            retained_later,
        )],
    );
    madness_b21_verdict_v1(
        &mut wrong,
        "madness 4: the declined game under B21",
        actor,
        &declined,
    );

    // Madness 5: the funded cast.
    let funded = match &copied {
        Ok(game) => madness_continued_v1(game, |game| {
            let (exiled, offer_at) = kitchen_imp_madness_offer_v1(game, actor, imp, true);
            act_v1(game, Action::ChooseMadnessCast(true));
            settle_choosing_v1(game, None);
            let live = game.objects.get(imp);
            let (zone, generation) = (live.zone, live.zone_change_count);
            let moved = zone_changes_of_v1(game, imp, offer_at);
            let casts = casts_of_v1(game, imp, offer_at);
            println!(
                "madness 5: the funded cast resolved: the Imp {zone:?} at generation \
                 {generation} (exiled at {exiled}), its zone change rows since the offer \
                 {moved:?}, its casts {casts}, black mana left {}",
                game.players[actor.index()].mana_pool[ManaColor::B.pool_index()]
            );
            if (zone, generation) != (Zone::Battlefield, exiled + 2)
                || casts != 1
                || reversal_rows_v1(game, imp) != (0, 0)
            {
                return Err(format!(
                    "setup failure: the funded Madness cast did not resolve: {zone:?} at \
                     {generation}, rows {moved:?}, casts {casts}"
                ));
            }
            let _ = madness_reading_v1(game, imp, entry, "madness 5: after the funded cast");
            Ok(())
        }),
        Err(reason) => Err(format!("the earlier game was not reached: {reason}")),
    };
    finished_verdicts_v1(
        &mut wrong,
        "madness 5: the actor paid {B} and the Imp resolved",
        &funded,
        &[],
    );

    // Madness 6: the same attempt with no retained reference.
    let mut plain = ready_v1(actor);
    let plain_imp = put(&mut plain, actor, "Kitchen Imp", Zone::Battlefield);
    let outcome = unfunded_madness_outcome_v1(&plain, actor, plain_imp, None, "madness 6");
    madness_verdict_v1(
        &mut wrong,
        "madness 6: the unfunded attempt on an Imp no Metamorph copied",
        &outcome,
    );

    // Madness 7: the unfunded attempt after the copy.
    let outcome = match &copied {
        Ok(game) => unfunded_madness_outcome_v1(game, actor, imp, entry, "madness 7"),
        Err(reason) => format!("not reached: {reason}"),
    };
    madness_verdict_v1(
        &mut wrong,
        "madness 7: the actor accepted with no black mana and the engine aborted the cast",
        &outcome,
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The `PaidCostCardCastAbortedV1` rows naming `imp` (position, restored
/// zone and generation) and the number of `HarvesterCastReversedV1` rows
/// naming it.
fn madness_rollbacks_v1(game: &GameState, imp: ObjectId) -> (Vec<(usize, Zone, u32)>, usize) {
    let mut paid = Vec::new();
    let mut harvester = 0;
    for (at, event) in game.engine.event_history.iter().enumerate() {
        match event {
            CommittedEvent::PaidCostCardCastAbortedV1 { restored } if restored.object == imp => {
                paid.push((
                    at,
                    restored.expected_zone,
                    restored.expected_zone_change_count,
                ));
            }
            CommittedEvent::HarvesterCastReversedV1 { restored, .. } if restored.object == imp => {
                harvester += 1;
            }
            _ => {}
        }
    }
    (paid, harvester)
}

/// The rewinds of `imp` (`copy_entry_v1::zone_and_zcc_from`) from each
/// start position, against the expected incarnation; Err names the first
/// wrong reading.
fn madness_rewinds_v1(
    game: &GameState,
    imp: ObjectId,
    readings: &[(&str, usize, (Zone, u32))],
) -> Result<(), String> {
    for &(what, start, expected) in readings {
        let read = crate::copy_entry_v1::zone_and_zcc_from(game, imp, start);
        if read != Some(expected) {
            return Err(format!(
                "wrong reading {what}: rewound to {read:?}, expected {expected:?}"
            ));
        }
    }
    Ok(())
}

/// Records a reading (`Ok` describes it, `Err` names what is wrong) against
/// `expectation`, printing it.
fn madness_reading_verdict_v1(
    wrong: &mut Vec<String>,
    label: &str,
    expectation: &str,
    reading: Result<String, String>,
) {
    let line = match reading {
        Ok(read) => format!("ok {label}: expected {expectation}, {read}"),
        Err(read) => format!("WRONG {label}: expected {expectation}, {read}"),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
}

/// `game` with every rollback row naming `imp` removed and exactly one
/// `PaidCostCardCastAbortedV1` restoring it to `zone` at `generation`
/// appended.
fn with_one_rollback_v1(game: &GameState, imp: ObjectId, zone: Zone, generation: u32) -> GameState {
    let mut altered = game.clone();
    let (paid, _) = madness_rollbacks_v1(game, imp);
    for &(at, _, _) in paid.iter().rev() {
        altered.engine.event_history.remove(at);
    }
    let end = altered.engine.event_history.len();
    altered
        .engine
        .event_history
        .insert(
            end,
            CommittedEvent::PaidCostCardCastAbortedV1 {
                restored: crate::effect::EffectObjectBinding {
                    object: imp,
                    expected_zone: zone,
                    expected_zone_change_count: generation,
                },
            },
        )
        .unwrap();
    altered
}

/// Rulings 1017-1028 (the retained-donor rollback after round 9), on the
/// game of `flat_v9_round8_madness_retained_copy`: the Metamorph copied the
/// actor's Kitchen Imp at generation g; Aether Spellbomb, Faithless Looting
/// and Madness exile it at g+2 and the engine issues the real offer. In
/// execution order:
/// - Rollback 1 (the headline): with no mana and no land, `actor` accepts
///   and the engine itself aborts the cast; the retained copy holds at the
///   first return after the abort (refused there on `ce28b344f`'s code, as
///   predicted; earlier refusals, driver halts and setup failures are named
///   apart).
/// - Rollback 2 (the repaired evidence, read after the headline): exactly
///   one `PaidCostCardCastAbortedV1` restoring the Imp to the graveyard at
///   g+4 and no Harvester reversal; rewound from the offer and from that
///   row, the Imp was in exile at g+2, and from the copy's entry on the
///   battlefield at g.
/// - Rollback 3: the post-abort game under B21 holds.
/// - Rollback 4 to 7: with that row removed, duplicated, restoring to exile,
///   or restoring at g+3, each alone, the retained copy is refused.
/// - Rollback 8 (the origin alone): the post-abort game with exactly one
///   such row appended by hand (any genuine one removed) rewinds to exile at
///   g+2 from the offer and to the battlefield at g from the copy: the
///   origin is the nearest earlier movement (the discard into exile), not
///   the restored graveyard.
/// - Rollback 9: the unfunded attempt on an Imp no Metamorph copied holds and
///   writes no rollback row.
/// - Rollback 10 (an ordinary graveyard control, tightly isolated): after a
///   declined offer the Imp went from exile to the graveyard at g+3; with
///   its generation raised by two and one row restoring it to the
///   graveyard at g+5 appended, as a graveyard cast's abort leaves it, the
///   rewind through that row gives the graveyard at g+3, and from the copy
///   the battlefield at g.
///
/// Every check runs and prints its verdict; the test fails at the end on any
/// wrong one.
#[test]
fn flat_v9_round9_madness_rollback_evidence() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let mut base = ready_v1(actor);
    let imp = put(&mut base, actor, "Kitchen Imp", Zone::Battlefield);
    let g = base.objects.get(imp).zone_change_count;
    let copied = reanimated_v1(&base, actor, imp);
    let entry = copied
        .as_ref()
        .ok()
        .and_then(|game| madness_copy_record_v1(game, imp))
        .map(|(_, entry, _, _)| entry);

    // Rollback 1 and 2.
    let (outcome, aborted) = match &copied {
        Ok(game) => unfunded_madness_attempt_v1(game, actor, imp, entry, "rollback 1"),
        Err(reason) => (format!("not reached: {reason}"), None),
    };
    madness_verdict_v1(
        &mut wrong,
        "rollback 1: the actor accepted with no black mana and the engine aborted the cast",
        &outcome,
    );
    let evidence = match (&aborted, entry) {
        (Some((game, offer_at, exiled)), Some(entry)) => {
            let (paid, harvester) = madness_rollbacks_v1(game, imp);
            match paid.as_slice() {
                [(at, Zone::Graveyard, restored)] if *restored == exiled + 2 && harvester == 0 => {
                    madness_rewinds_v1(
                        game,
                        imp,
                        &[
                            ("from the offer", *offer_at, (Zone::Exile, *exiled)),
                            ("from the rollback row", *at, (Zone::Exile, *exiled)),
                            ("from the copy", entry + 1, (Zone::Battlefield, g)),
                        ],
                    )
                    .map(|()| {
                        format!(
                            "one rollback row at {at}, exile at g+2 from the offer and the row, \
                             the battlefield at g from the copy"
                        )
                    })
                }
                _ => Err(format!(
                    "wrong reading: rollback rows {paid:?}, Harvester reversals {harvester}"
                )),
            }
        }
        _ => Err(format!("not reached: {outcome}")),
    };
    madness_reading_verdict_v1(
        &mut wrong,
        "rollback 2: the abort's evidence",
        "one restoration to the graveyard at g+4, exile at g+2 from the offer",
        evidence,
    );

    // Rollback 3 to 7.
    let post_abort: Result<GameState, String> = match &aborted {
        Some((game, _, _)) => Ok(game.clone()),
        None => Err(format!("no confirmed abort: {outcome}")),
    };
    madness_b21_verdict_v1(
        &mut wrong,
        "rollback 3: the post-abort game under B21",
        actor,
        &post_abort,
    );
    let exiled = aborted.as_ref().map_or(g + 2, |&(_, _, exiled)| exiled);
    type RowEditV1 = (&'static str, fn(&GameState, usize, u32) -> GameState);
    let edits: [RowEditV1; 4] = [
        ("rollback 4: the rollback row removed", |game, at, _| {
            let mut altered = game.clone();
            altered.engine.event_history.remove(at);
            altered
        }),
        ("rollback 5: the rollback row duplicated", |game, at, _| {
            let row = serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap();
            with_history_row_inserted_v1(game, at + 1, row)
        }),
        (
            "rollback 6: the rollback row restoring to exile",
            |game, at, _| {
                with_history_row_v1(game, at, |row| {
                    row["PaidCostCardCastAbortedV1"]["restored"]["expected_zone"] =
                        serde_json::json!("Exile");
                })
            },
        ),
        (
            "rollback 7: the rollback row restoring at g+3",
            |game, at, exiled| {
                with_history_row_v1(game, at, |row| {
                    row["PaidCostCardCastAbortedV1"]["restored"]["expected_zone_change_count"] =
                        (exiled + 1).into();
                })
            },
        ),
    ];
    for (label, edit) in edits {
        let row = post_abort
            .as_ref()
            .ok()
            .and_then(|game| madness_rollbacks_v1(game, imp).0.first().map(|row| row.0));
        match (&post_abort, row) {
            (Ok(game), Some(at)) => verdict_v1(&mut wrong, label, &edit(game, at, exiled), true),
            _ => {
                let line = format!("WRONG {label}: not reached: no rollback row ({outcome})");
                println!("{line}");
                wrong.push(line);
            }
        }
    }

    // Rollback 8: the origin alone.
    let isolated = match (&aborted, entry) {
        (Some((game, offer_at, exiled)), Some(entry)) => {
            let altered = with_one_rollback_v1(game, imp, Zone::Graveyard, exiled + 2);
            madness_rewinds_v1(
                &altered,
                imp,
                &[
                    ("from the offer", *offer_at, (Zone::Exile, *exiled)),
                    ("from the copy", entry + 1, (Zone::Battlefield, g)),
                ],
            )
            .map(|()| "exile at g+2 from the offer, the battlefield at g from the copy".into())
        }
        _ => Err(format!("not reached: {outcome}")),
    };
    madness_reading_verdict_v1(
        &mut wrong,
        "rollback 8: one restoration to the graveyard appended by hand",
        "the origin from the nearest earlier movement, exile",
        isolated,
    );

    // Rollback 9: no retained reference.
    let mut plain = ready_v1(actor);
    let plain_imp = put(&mut plain, actor, "Kitchen Imp", Zone::Battlefield);
    let (plain_outcome, plain_aborted) =
        unfunded_madness_attempt_v1(&plain, actor, plain_imp, None, "rollback 9");
    let plain_reading = match &plain_aborted {
        Some((game, _, _)) if plain_outcome == "held" => {
            match madness_rollbacks_v1(game, plain_imp) {
                (paid, 0) if paid.is_empty() => Ok("held, no rollback row".to_string()),
                (paid, harvester) => Err(format!(
                    "wrong reading: rollback rows {paid:?}, Harvester reversals {harvester}"
                )),
            }
        }
        _ => Err(format!("not held or not reached: {plain_outcome}")),
    };
    madness_reading_verdict_v1(
        &mut wrong,
        "rollback 9: the unfunded attempt on an Imp no Metamorph copied",
        "held, with no rollback row",
        plain_reading,
    );

    // Rollback 10: an ordinary graveyard restoration, tightly isolated.
    let declined = match &copied {
        Ok(game) => madness_continued_v1(game, |game| {
            let (exiled, _) = kitchen_imp_madness_offer_v1(game, actor, imp, false);
            act_v1(game, Action::ChooseMadnessCast(false));
            settle_choosing_v1(game, None);
            let live = game.objects.get(imp);
            if (live.zone, live.zone_change_count) != (Zone::Graveyard, exiled + 1) {
                return Err("setup: the decline did not put the Imp into the graveyard".into());
            }
            Ok(())
        }),
        Err(reason) => Err(format!("the earlier game was not reached: {reason}")),
    };
    let ordinary = match (&declined, entry) {
        (Ok(game), Some(entry)) => {
            let in_graveyard = game.objects.get(imp).zone_change_count;
            let mut altered = game.clone();
            altered.objects.get_mut(imp).zone_change_count = in_graveyard + 2;
            let altered = with_one_rollback_v1(&altered, imp, Zone::Graveyard, in_graveyard + 2);
            let row = altered.engine.event_history.len() - 1;
            madness_rewinds_v1(
                &altered,
                imp,
                &[
                    ("through the row", row, (Zone::Graveyard, in_graveyard)),
                    ("from the copy", entry + 1, (Zone::Battlefield, g)),
                ],
            )
            .map(|()| "the graveyard origin kept, the battlefield at g from the copy".into())
        }
        (Err(reason), _) => Err(format!("not reached: {reason}")),
        (Ok(_), None) => Err("not reached: no copy entry".into()),
    };
    madness_reading_verdict_v1(
        &mut wrong,
        "rollback 10: an ordinary graveyard restoration after the declined offer",
        "the graveyard at the generation it was cast from",
        ordinary,
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1039-1048, item 2: the aborted Kitchen Imp game of
/// `flat_v9_round9_madness_rollback_evidence` (the Metamorph copied the Imp
/// at g; the discard exiled it at g+2; the failed Madness cast restored it
/// to the graveyard at g+4, with its one rollback row). An aborted cast
/// restores to its origin, or a failed Madness cast from exile to the
/// graveyard (`engine::abort_cast`); no other pair.
/// - Origin 1: the genuine game rewinds from the rollback row to exile at
///   g+2 and from the copy to the battlefield at g.
/// - Origin 2 and 3: with only the discard row's destination changed from
///   exile to the library, the rollback row and the live graveyard
///   incarnation unchanged, the direct rewind from the rollback row has no
///   legal origin (None), and the retained copy is refused (its message
///   printed).
/// - Origin 4 (isolated): after the abort, the Imp's generation raised by two
///   and one more rollback row restoring it to the graveyard appended, as an
///   ordinary graveyard cast's abort leaves it: the nearest evidence is the
///   earlier rollback row (an intervening newer move than the discard), so
///   the rewind from the new row gives the graveyard at g+4, and from the
///   copy the battlefield at g.
#[test]
fn flat_v9_round9_madness_origin_pair() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let mut base = ready_v1(actor);
    let imp = put(&mut base, actor, "Kitchen Imp", Zone::Battlefield);
    let g = base.objects.get(imp).zone_change_count;
    let copied = reanimated_v1(&base, actor, imp);
    let entry = copied
        .as_ref()
        .ok()
        .and_then(|game| madness_copy_record_v1(game, imp))
        .map(|(_, entry, _, _)| entry);
    let (outcome, aborted) = match &copied {
        Ok(game) => unfunded_madness_attempt_v1(game, actor, imp, entry, "origin pair"),
        Err(reason) => (format!("not reached: {reason}"), None),
    };
    let setup = match (aborted, entry) {
        (Some((game, offer_at, exiled)), Some(entry)) => {
            let (paid, harvester) = madness_rollbacks_v1(&game, imp);
            match paid.as_slice() {
                [(row, Zone::Graveyard, restored)] if *restored == exiled + 2 && harvester == 0 => {
                    Ok((game, *row, offer_at, exiled, entry))
                }
                _ => Err(format!(
                    "no single rollback row after the abort ({outcome}): {paid:?}, Harvester \
                     reversals {harvester}"
                )),
            }
        }
        _ => Err(format!("no confirmed abort: {outcome}")),
    };
    let (game, row, offer_at, exiled, entry) = match setup {
        Ok(found) => found,
        Err(reason) => {
            for label in ["origin 1", "origin 2", "origin 3", "origin 4"] {
                let line = format!("WRONG {label}: not reached: {reason}");
                println!("{line}");
                wrong.push(line);
            }
            panic!("wrong verdicts:\n{}", wrong.join("\n"));
        }
    };

    // Origin 1: the genuine Madness transition.
    madness_reading_verdict_v1(
        &mut wrong,
        "origin 1: the genuine abort",
        "exile at g+2 from the rollback row, the battlefield at g from the copy",
        madness_rewinds_v1(
            &game,
            imp,
            &[
                ("from the rollback row", row, (Zone::Exile, exiled)),
                ("from the copy", entry + 1, (Zone::Battlefield, g)),
            ],
        )
        .map(|()| "as expected".to_string()),
    );

    // Origin 2 and 3: the discard's destination alone changed to the library.
    let discard = (entry + 1..offer_at)
        .find(|&at| {
            matches!(
                game.engine.event_history.get(at),
                Some(CommittedEvent::ZoneChange { object, from: Zone::Hand, to: Zone::Exile, .. })
                    if *object == imp
            )
        })
        .expect("the discard into exile");
    let to_library = with_history_row_v1(&game, discard, |value| {
        value["ZoneChange"]["to"] = serde_json::json!("Library");
    });
    let read = crate::copy_entry_v1::zone_and_zcc_from(&to_library, imp, row);
    madness_reading_verdict_v1(
        &mut wrong,
        "origin 2: the discard row's destination the library, the direct rewind",
        "no legal origin (None) for a graveyard restoration",
        if read.is_none() {
            Ok("None".to_string())
        } else {
            Err(format!("wrong reading: rewound to {read:?}"))
        },
    );
    println!(
        "origin 3: copied token abilities {:?}",
        crate::event::validate_copied_token_abilities_v1(&to_library)
    );
    verdict_v1(
        &mut wrong,
        "origin 3: the discard row's destination the library, the retained copy",
        &to_library,
        true,
    );

    // Origin 4: a later ordinary graveyard restoration.
    let mut later = game.clone();
    later.objects.get_mut(imp).zone_change_count = exiled + 4;
    let end = later.engine.event_history.len();
    later
        .engine
        .event_history
        .insert(
            end,
            CommittedEvent::PaidCostCardCastAbortedV1 {
                restored: crate::effect::EffectObjectBinding {
                    object: imp,
                    expected_zone: Zone::Graveyard,
                    expected_zone_change_count: exiled + 4,
                },
            },
        )
        .unwrap();
    madness_reading_verdict_v1(
        &mut wrong,
        "origin 4: a later ordinary graveyard restoration after the Madness abort",
        "the graveyard at g+4 from the new row, the battlefield at g from the copy",
        madness_rewinds_v1(
            &later,
            imp,
            &[
                ("from the new row", end, (Zone::Graveyard, exiled + 2)),
                ("from the copy", entry + 1, (Zone::Battlefield, g)),
            ],
        )
        .map(|()| "as expected".to_string()),
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1053-1062: on `game` (idle, `actor` to act, the Imp in its
/// owner's graveyard), `actor` reanimates the Imp. Returns the new
/// generation, or why the play stopped.
fn madness_reanimate_imp_v1(
    game: &mut GameState,
    actor: PlayerId,
    imp: ObjectId,
) -> Result<u32, String> {
    let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let reanimate = put(game, actor, "Reanimate", Zone::Hand);
        add_mana_v1(game, actor, &[(ManaColor::B, 1)]);
        cast_v1(game, reanimate, &[Target::Object(imp)]);
        settle_choosing_v1(game, None);
    }));
    if let Err(payload) = played {
        let text = panic_text_v1(payload.as_ref());
        return Err(format!(
            "the Imp's reanimation stopped: {}",
            text.lines().next().unwrap_or_default()
        ));
    }
    let live = game.objects.get(imp);
    if live.zone != Zone::Battlefield {
        return Err(format!(
            "setup: the Imp was not reanimated: {:?}",
            live.zone
        ));
    }
    Ok(live.zone_change_count)
}

/// Rulings 1053-1062: `actor` casts Assimilation Aegis, which exiles the
/// opponent's `elves`, and equips it to `imp`, which becomes a copy of the
/// Elves (the supported route of `standard_magezero_family_ef_v1.rs`,
/// writer `standard_cards_v1::apply_aegis_copy`). The play runs to idle
/// under `catch_unwind`, so a driver halt after the layer leaves the state
/// as it stood. Returns how the play ended.
fn madness_aegis_layer_v1(
    game: &mut GameState,
    actor: PlayerId,
    imp: ObjectId,
    elves: ObjectId,
) -> String {
    let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let aegis = put(game, actor, "Assimilation Aegis", Zone::Hand);
        add_mana_v1(game, actor, &[(ManaColor::W, 1), (ManaColor::U, 2)]);
        cast_v1(game, aegis, &[]);
        run_until_v1(game, idle_v1, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(elves)) =>
            {
                Some(Action::ChooseTarget(Target::Object(elves)))
            }
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(elves)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(elves)))
            }
            _ => None,
        });
        assert_eq!(
            game.objects.get(elves).zone,
            Zone::Exile,
            "Assimilation Aegis exiled the opponent's Elves"
        );
        add_mana_v1(game, actor, &[(ManaColor::W, 2)]);
        activate_v1(game, aegis, 0, &[Target::Object(imp)]);
        settle_choosing_v1(game, None);
    }));
    match played {
        Ok(()) => "played to idle".to_string(),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            format!(
                "stopped (engine halt {:?}): {}",
                game.engine.halted,
                text.lines().next().unwrap_or_default()
            )
        }
    }
}

/// Rulings 1053-1062: the readings of the retained Metamorph copy of the
/// Imp at `moment`: the direct rewind of the Imp from the copy's entry
/// (expected on the battlefield at `g`) and the retained verdict (held).
fn madness_donor_readings_v1(
    wrong: &mut Vec<String>,
    label: &str,
    game: &GameState,
    imp: ObjectId,
    entry: usize,
    g: u32,
) {
    madness_reading_verdict_v1(
        wrong,
        &format!("{label}: the direct rewind"),
        "the battlefield at g from the copy",
        madness_rewinds_v1(
            game,
            imp,
            &[("from the copy", entry + 1, (Zone::Battlefield, g))],
        )
        .map(|()| "as expected".to_string()),
    );
    verdict_v1(wrong, &format!("{label}: the retained copy"), game, false);
}

/// Rulings 1053-1062 (the physical donor of the Madness check): the
/// Kitchen Imp game with the opponent's Llanowar Elves also on the
/// battlefield; the reanimated Metamorph copied the Imp at g.
/// - Aegis A (after the genuine recorded abort): `actor` reanimates the Imp
///   (a new generation, g+5). Before the layer the Imp rewinds from the copy
///   to the battlefield at g and the retained copy holds (A1). Assimilation
///   Aegis then exiles the opponent's Elves and is equipped to the Imp, which
///   becomes Llanowar Elves; asserted: that new incarnation, its saved
///   physical printing (Kitchen Imp), the effective Elves, and the Metamorph
///   still a Kitchen Imp. The rewind and the retained copy are read again,
///   whatever the driver returned (A2): today's borrowed face shows nothing
///   of whether the exiled Imp could use Madness, nor of the copied
///   generation's definition.
/// - Aegis B (the no-abort control after a declined offer, which isolates
///   the definition check): the same reanimation and layer; the retained copy
///   holds before (B1) and after (B2) the layer, and with the Metamorph's
///   prepared and final rows naming Llanowar Elves (today's borrowed face)
///   as the copied definition it is refused (B3, its message printed).
#[test]
fn flat_v9_round9_madness_aegis_donor() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let (imp_def, elves_def) = (card("Kitchen Imp"), card("Llanowar Elves"));
    let mut base = ready_v1(actor);
    let imp = put(&mut base, actor, "Kitchen Imp", Zone::Battlefield);
    let elves = put(&mut base, opponent, "Llanowar Elves", Zone::Battlefield);
    let g = base.objects.get(imp).zone_change_count;
    let copied = reanimated_v1(&base, actor, imp);
    let record = copied
        .as_ref()
        .ok()
        .and_then(|game| madness_copy_record_v1(game, imp));
    let (Ok(copied), Some((copy_row, entry, _, metamorph))) = (copied, record) else {
        panic!("setup: no retained Metamorph copy of the Imp");
    };
    let layered = |game: &GameState, route: &str| {
        let live = game.objects.get(imp);
        let link = live_link_v1(game, imp);
        let printing = crate::standard_cards_v1::archived_copy_printing(game, link, live.card_def);
        println!(
            "{route}: the Imp {:?} at {} as {:?} (saved printing {printing:?}); the Metamorph {:?} \
             as {:?}",
            live.zone,
            live.zone_change_count,
            live.name,
            game.objects.get(metamorph).zone,
            game.objects.get(metamorph).card_def
        );
        live.zone == Zone::Battlefield
            && live.card_def == elves_def
            && printing == Some(imp_def)
            && engine::object_has_type(game, imp, crate::card_def::CardType::Creature)
            && game.objects.get(metamorph).zone == Zone::Battlefield
            && game.objects.get(metamorph).card_def == imp_def
    };

    // Aegis A: after the genuine recorded abort.
    let (outcome, aborted) =
        unfunded_madness_attempt_v1(&copied, actor, imp, Some(entry), "aegis A");
    match aborted {
        Some((mut game, _, exiled)) if madness_rollbacks_v1(&game, imp).0.len() == 1 => {
            match madness_reanimate_imp_v1(&mut game, actor, imp) {
                Ok(generation) if generation == exiled + 3 => {
                    madness_donor_readings_v1(
                        &mut wrong,
                        "aegis A1: the reanimated Imp before the layer",
                        &game,
                        imp,
                        entry,
                        g,
                    );
                    let ended = madness_aegis_layer_v1(&mut game, actor, imp, elves);
                    println!("aegis A2: the Aegis play {ended}");
                    if layered(&game, "aegis A2") {
                        madness_donor_readings_v1(
                            &mut wrong,
                            "aegis A2: the reanimated Imp a copy of the Elves",
                            &game,
                            imp,
                            entry,
                            g,
                        );
                    } else {
                        let line =
                            format!("WRONG aegis A2: setup: the layer did not apply ({ended})");
                        println!("{line}");
                        wrong.push(line);
                    }
                }
                other => {
                    let line = format!("WRONG aegis A: setup: reanimation {other:?}");
                    println!("{line}");
                    wrong.push(line);
                }
            }
        }
        _ => {
            let line = format!("WRONG aegis A: not reached: no recorded abort ({outcome})");
            println!("{line}");
            wrong.push(line);
        }
    }

    // Aegis B: the no-abort control after a declined offer.
    let mut declined = copied.clone();
    let setup = madness_continued_v1(&declined, |game| {
        kitchen_imp_madness_offer_v1(game, actor, imp, false);
        act_v1(game, Action::ChooseMadnessCast(false));
        settle_choosing_v1(game, None);
        Ok(())
    });
    match setup {
        Ok(game) => declined = game,
        Err(reason) => panic!("setup: the declined offer: {reason}"),
    }
    match madness_reanimate_imp_v1(&mut declined, actor, imp) {
        Ok(_) => {
            verdict_v1(
                &mut wrong,
                "aegis B1: the reanimated Imp before the layer, no abort",
                &declined,
                false,
            );
            let ended = madness_aegis_layer_v1(&mut declined, actor, imp, elves);
            println!("aegis B2: the Aegis play {ended}");
            if layered(&declined, "aegis B2") {
                verdict_v1(
                    &mut wrong,
                    "aegis B2: the reanimated Imp a copy of the Elves, no abort",
                    &declined,
                    false,
                );
                let prepared =
                    serde_json::to_value(declined.engine.event_history.get(copy_row).unwrap())
                        .unwrap()["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]
                        ["prepared_at"]
                        .as_u64();
                let mut borrowed = with_history_row_v1(&declined, copy_row, |row| {
                    row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["copied"]
                        ["card_def"] = elves_def.into();
                });
                if let Some(prepared) = prepared {
                    borrowed = with_history_row_v1(&borrowed, prepared as usize, |row| {
                        row["MeddlingMageEntryV1"]["journal"]["NoncastCopyPrepared"]["copy"]
                            ["copied"]["card_def"] = elves_def.into();
                    });
                }
                verdict_v1(
                    &mut wrong,
                    "aegis B3: the retained copy naming Llanowar Elves, today's borrowed face",
                    &borrowed,
                    true,
                );
            } else {
                let line = format!("WRONG aegis B2: setup: the layer did not apply ({ended})");
                println!("{line}");
                wrong.push(line);
            }
        }
        Err(reason) => {
            let line = format!("WRONG aegis B: setup: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Review of PR #1173 at c1bcc9281, finding 3 (rulings 887-903), under
/// `popular-202612-fixtures` only. The opponent casts Mockingbird, which
/// enters as a copy of its Llanowar Elves (a Bird with flying: the creature
/// grant its entry application records). On `actor`'s next turn:
/// - On a clone, Fractured Identity exiles the plain Elves and `actor`
///   creates a receipt-free Elves token with no grant: the Metamorph
///   copying it holds (the plain token default).
/// - Fractured Identity exiles the Mockingbird and `actor` creates a
///   receipt-free Elves token that inherits the grant (Bird, flying). The
///   evidence rows are traced and printed: the grant's entry application,
///   Fractured Identity's target row and cast, the exile, the rows between
///   it and the creation, and the creation. The Metamorph copying the token
///   holds; with the Mockingbird's entry application replaced by an
///   unrelated row (a missing grant), with that application's values
///   without the grant (a wrong one), or with Fractured Identity's target
///   row under the Mockingbird cast's identity, it is refused.
///
/// Every check runs and prints its verdict (five); the test fails at the
/// end on any wrong one.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round8_popular_fractured_identity_grant() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let elves_def = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let row_where = |game: &GameState, test: &dyn Fn(&serde_json::Value) -> bool| {
        (0..game.engine.event_history.len())
            .find(|&at| {
                test(&serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap())
            })
            .expect("the evidence row")
    };
    let granted = |game: &GameState, object: ObjectId| {
        engine::has_effective_subtype(game, object, crate::card_def::Subtype::Bird)
            && engine::has_effective_keyword(game, object, crate::card_def::Keywords::FLYING)
    };
    let mut state = ready_v1(actor);
    let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
    let bird = put(&mut state, opponent, "Mockingbird", Zone::Hand);
    let fractured = put(&mut state, actor, "Fractured Identity", Zone::Hand);
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == opponent && state.step == Step::Main1 && idle_v1(state, decision)
        },
        |_, _| None,
    );
    add_mana_v1(&mut state, opponent, &[(ManaColor::U, 1)]);
    cast_v1(&mut state, bird, &[]);
    let chose = std::cell::Cell::new(false);
    run_until_v1(&mut state, idle_v1, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if *source == bird => {
            let candidates =
                crate::copy_entry_v1::creature_candidates(state, live_link_v1(state, bird))?;
            let index = candidates
                .iter()
                .position(|&candidate| candidate == elves)?;
            chose.set(true);
            Some(Action::ChooseEffectOption(
                u16::try_from(index + 1).unwrap(),
            ))
        }
        _ => None,
    });
    assert!(
        chose.get() && state.objects.get(bird).card_def == elves_def && granted(&state, bird),
        "the opponent's Mockingbird entered as its Llanowar Elves, a Bird with flying"
    );
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let fractured_identity = |game: &mut GameState, target: ObjectId| {
        let before = token_copies_v1(game, actor, elves_def);
        add_mana_v1(
            game,
            actor,
            &[(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)],
        );
        cast_v1(game, fractured, &[Target::Object(target)]);
        settle_choosing_v1(game, None);
        let made: Vec<ObjectId> = token_copies_v1(game, actor, elves_def)
            .into_iter()
            .filter(|token| !before.contains(token))
            .collect();
        let [token] = made.as_slice() else {
            panic!("one Elves token for the actor: {made:?}");
        };
        assert!(
            game.objects.get(target).zone == Zone::Exile && token_receipts_v1(game).is_empty(),
            "Fractured Identity exiled its target; the token has no receipt"
        );
        *token
    };

    let mut plain = state.clone();
    let plain_token = fractured_identity(&mut plain, elves);
    assert!(
        !granted(&plain, plain_token),
        "the plain Elves token has no grant"
    );
    finished_verdicts_v1(
        &mut wrong,
        "Fractured Identity copied the opponent's plain Llanowar Elves",
        &reanimated_v1(&plain, actor, plain_token),
        &[],
    );

    let token = fractured_identity(&mut state, bird);
    assert!(
        granted(&state, token),
        "the Elves token inherited the grant: a Bird with flying"
    );
    let history = &state.engine.event_history;
    let applied = row_where(&state, &|row| {
        row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"]["object"].as_u64()
            == Some(u64::from(bird.0))
    });
    let cast_of = |spell: ObjectId| {
        history
            .iter()
            .find_map(|event| match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == spell => {
                    Some(receipt.stack_item_id)
                }
                _ => None,
            })
            .expect("the cast's published identity")
    };
    let (fractured_cast, bird_cast) = (cast_of(fractured), cast_of(bird));
    let target_row = targeted_row_v1(&state, bird, fractured_cast);
    let exiled = row_where(&state, &|row| {
        row["ZoneChange"]["object"].as_u64() == Some(u64::from(bird.0))
            && row["ZoneChange"]["to"].as_str() == Some("Exile")
    });
    let created = row_where(&state, &|row| {
        row["CreateToken"]["object"].as_u64() == Some(u64::from(token.0))
    });
    let between: Vec<String> = (exiled + 1..created)
        .map(|at| {
            let row = serde_json::to_value(history.get(at).unwrap()).unwrap();
            row.as_object()
                .and_then(|object| object.keys().next().cloned())
                .or_else(|| row.as_str().map(str::to_string))
                .unwrap_or_default()
        })
        .collect();
    println!(
        "Fractured Identity's evidence rows: grant {applied}, target {target_row}, exile \
         {exiled}, creation {created}; rows between the exile and the creation: {between:?}"
    );
    assert!(
        applied < target_row && target_row < exiled && exiled < created,
        "the grant's entry application, Fractured Identity's target row, the exile, then the \
         creation"
    );
    let missing: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, applied, |row| {
            *row = serde_json::json!({"LifeGain": {"player": 1, "amount": 0}});
        })
    };
    let without_grant: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, applied, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]["mods"]
                .as_object_mut()
                .expect("the application's modifications")
                .remove("creature_grant_v1");
        })
    };
    let other_identity: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, target_row, |row| {
            row["Targeted"]["targeting_stack_item"] = bird_cast.0.into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Fractured Identity copied the opponent's Mockingbird as Llanowar Elves",
        &reanimated_v1(&state, actor, token),
        &[
            (
                "the Mockingbird's entry application replaced by an unrelated row",
                missing,
            ),
            (
                "the Mockingbird's entry application values without the creature grant",
                without_grant,
            ),
            (
                "Fractured Identity's target row under the Mockingbird cast's identity",
                other_identity,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// B21 for a game whose copies carry no receipt identity: the genuine game
/// `state` (idle, `actor` to act) rebuilt under B21's seeds 1 to 3 and a
/// full reversal of every stack identity it names keeps passing
/// `validate_retained`, and each rebuilt session offers the live menu
/// (`assert_renumbered_copy_entries_hold_v1` without its record edits).
#[cfg(feature = "popular-202612-fixtures")]
fn assert_relabeled_game_holds_v1(label: &str, actor: PlayerId, state: &GameState) {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    validate_retained(state).unwrap_or_else(|error| panic!("{label}: live: {error}"));
    let run = RunV1::new(label.into(), actor, state.clone());
    let ids: Vec<u64> = renumbering_v1(state, 1).1.into_keys().collect();
    assert!(ids.len() > 1, "{label}: {ids:?}");
    let reversal: std::collections::BTreeMap<u64, u64> =
        ids.iter().copied().zip(ids.iter().rev().copied()).collect();
    for (seed, full_reversal) in [(1, false), (2, false), (3, false), (1, true)] {
        let (objects, mut stack_items) = renumbering_v1(state, seed);
        if full_reversal {
            stack_items = reversal.clone();
        }
        let label = format!("{label}, seed {seed}, full reversal {full_reversal}");
        let renumbered = relabeled_state_v1(state, &objects, &stack_items);
        validate_retained(&renumbered).unwrap_or_else(|error| panic!("{label}: {error}"));
        let rebuilt = relabeled_session_v1(&run.session, &objects, &stack_items);
        let menu = rebuilt
            .diagnostic_current_action_semantics()
            .unwrap_or_else(|| panic!("{label}: {:?}", rebuilt.current_response()));
        assert_eq!(
            menu_rows_v1(&menu, None),
            menu_rows_v1(&run.menu(), Some(&objects)),
            "{label}"
        );
    }
}

/// The B21 verdict of `assert_relabeled_game_holds_v1` on a finished game,
/// or a wrong "not reached" naming why there is none.
#[cfg(feature = "popular-202612-fixtures")]
fn finished_relabeled_verdict_v1(
    wrong: &mut Vec<String>,
    label: &str,
    actor: PlayerId,
    finished: &Result<GameState, String>,
) {
    match finished {
        Ok(game) => b21_verdict_v1(wrong, label, || {
            assert_relabeled_game_holds_v1(label, actor, game);
        }),
        Err(reason) => {
            let line = format!("WRONG {label}: B21 not reached: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }
}

/// Whether `object` has the Mockingbird grant: a Bird with flying.
#[cfg(feature = "popular-202612-fixtures")]
fn bird_granted_v1(state: &GameState, object: ObjectId) -> bool {
    engine::has_effective_subtype(state, object, crate::card_def::Subtype::Bird)
        && engine::has_effective_keyword(state, object, crate::card_def::Keywords::FLYING)
}

/// The board of `flat_v9_round8_popular_fractured_identity_grant` before
/// Fractured Identity: the opponent's Mockingbird entered as its Llanowar
/// Elves, a Bird with flying (the grant its entry application records);
/// `actor`'s next main phase, Fractured Identity in hand. Returns the game,
/// the plain Elves, the Mockingbird and Fractured Identity.
#[cfg(feature = "popular-202612-fixtures")]
fn mockingbird_elves_v1(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let elves_def = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
    let bird = put(&mut state, opponent, "Mockingbird", Zone::Hand);
    let fractured = put(&mut state, actor, "Fractured Identity", Zone::Hand);
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == opponent && state.step == Step::Main1 && idle_v1(state, decision)
        },
        |_, _| None,
    );
    add_mana_v1(&mut state, opponent, &[(ManaColor::U, 1)]);
    cast_v1(&mut state, bird, &[]);
    let chose = std::cell::Cell::new(false);
    run_until_v1(&mut state, idle_v1, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if *source == bird => {
            let candidates =
                crate::copy_entry_v1::creature_candidates(state, live_link_v1(state, bird))?;
            let index = candidates
                .iter()
                .position(|&candidate| candidate == elves)?;
            chose.set(true);
            Some(Action::ChooseEffectOption(
                u16::try_from(index + 1).unwrap(),
            ))
        }
        _ => None,
    });
    assert!(
        chose.get()
            && state.objects.get(bird).card_def == elves_def
            && bird_granted_v1(&state, bird),
        "the opponent's Mockingbird entered as its Llanowar Elves, a Bird with flying"
    );
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    (state, [elves, bird, fractured])
}

/// `actor` casts Fractured Identity at `first`; with `retarget`, `actor`'s
/// Misdirection then changes its target to `retarget` (recorded under
/// Fractured Identity's identity; its normal cost {3}{U}{U} is supplied).
/// It resolves, exiling its final target. Asserts the exile and that no
/// receipt names the token; returns the one new token `actor` created, of
/// the final target's definition.
#[cfg(feature = "popular-202612-fixtures")]
fn fractured_identity_token_v1(
    state: &mut GameState,
    actor: PlayerId,
    fractured: ObjectId,
    first: ObjectId,
    retarget: Option<ObjectId>,
) -> ObjectId {
    let definition = state.objects.get(retarget.unwrap_or(first)).card_def;
    let before = token_copies_v1(state, actor, definition);
    add_mana_v1(
        state,
        actor,
        &[(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)],
    );
    cast_v1(state, fractured, &[Target::Object(first)]);
    match retarget {
        Some(retarget) => {
            let misdirection = put(state, actor, "Misdirection", Zone::Hand);
            add_mana_v1(state, actor, &[(ManaColor::U, 2), (ManaColor::C, 3)]);
            // Payment arranged: `actor` acts with Fractured Identity on top
            // of the stack and Misdirection castable.
            let offered = next_v1(state);
            assert!(
                matches!(
                    &offered,
                    Decision::CastSpellOrPass { player, castable_spells, .. }
                        if *player == actor && castable_spells.contains(&misdirection)
                ) && state
                    .stack
                    .last()
                    .is_some_and(|item| item.source == fractured),
                "Misdirection is castable by the actor over Fractured Identity: {offered:?}"
            );
            act_v1(state, Action::CastSpell(misdirection));
            let spell_targeted = std::cell::Cell::new(false);
            let retargeted = std::cell::Cell::new(false);
            run_until_v1(state, idle_v1, |_, decision| match decision {
                Decision::ChooseCastMode { .. } => {
                    Some(Action::ChooseCastMode(crate::engine::CastMode::Normal))
                }
                Decision::ChooseTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(fractured)) =>
                {
                    spell_targeted.set(true);
                    Some(Action::ChooseTarget(Target::Object(fractured)))
                }
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&Target::Object(retarget)) =>
                {
                    retargeted.set(true);
                    Some(Action::ChooseEffectTarget(Target::Object(retarget)))
                }
                _ => None,
            });
            assert!(
                spell_targeted.get() && retargeted.get(),
                "Misdirection targeted Fractured Identity and chose its new target"
            );
        }
        None => settle_choosing_v1(state, None),
    }
    let made: Vec<ObjectId> = token_copies_v1(state, actor, definition)
        .into_iter()
        .filter(|token| !before.contains(token))
        .collect();
    let [token] = made.as_slice() else {
        panic!("one token copy for the actor: {made:?}");
    };
    let exiled = retarget.unwrap_or(first);
    assert!(
        state.objects.get(exiled).zone == Zone::Exile && token_receipts_v1(state).is_empty(),
        "Fractured Identity exiled its final target; no receipt names the token"
    );
    *token
}

/// Ocelot Pride and nine Sol Rings are put onto `actor`'s battlefield (the
/// city's blessing with `token`), `actor` gains 1 life, and the game plays
/// on to `actor`'s next main phase: at the end step the Pride makes its Cat
/// and copies each token that entered that turn, `token` among them.
/// Asserts the order (the turn's upkeep, `token`'s creation, the end step,
/// the Cat, then the copy) and returns the copy of `token`.
#[cfg(feature = "popular-202612-fixtures")]
fn pride_copying_v1(state: &mut GameState, actor: PlayerId, token: ObjectId) -> ObjectId {
    let definition = state.objects.get(token).card_def;
    let cat_def = crate::card_def::card_id_by_name("Cat Token").unwrap();
    let before = token_copies_v1(state, actor, definition);
    put(state, actor, "Ocelot Pride", Zone::Battlefield);
    for _ in 0..9 {
        put(state, actor, "Sol Ring", Zone::Battlefield);
    }
    crate::event::propose_and_commit(state, crate::event::ProposedEvent::life_gain(actor, 1));
    let turn = state.turn;
    run_until_v1(
        state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let copies: Vec<ObjectId> = token_copies_v1(state, actor, definition)
        .into_iter()
        .filter(|copy| !before.contains(copy))
        .collect();
    let [copy] = copies.as_slice() else {
        panic!("one copy of the token: {copies:?}");
    };
    let history = &state.engine.event_history;
    let created = |object: ObjectId| {
        (0..history.len())
            .find(|&at| {
                matches!(
                    history.get(at),
                    Some(CommittedEvent::CreateToken { object: made, .. }) if *made == object
                )
            })
            .expect("the creation")
    };
    let (original, copied) = (created(token), created(*copy));
    let upkeep = (0..original)
        .rev()
        .find(|&at| matches!(history.get(at), Some(CommittedEvent::UpkeepBegan { .. })))
        .expect("the turn's upkeep");
    let end_step = (original..history.len())
        .find(|&at| {
            matches!(history.get(at), Some(CommittedEvent::BeginningEndStep { active_player, .. })
                if *active_player == actor)
        })
        .expect("the actor's end step");
    let cat = (end_step..history.len())
        .find(|&at| {
            matches!(history.get(at), Some(CommittedEvent::CreateToken { token_def, controller, .. })
                if *token_def == cat_def && *controller == actor)
        })
        .expect("the Pride's Cat");
    assert!(
        upkeep < original
            && !(original..end_step)
                .any(|at| matches!(history.get(at), Some(CommittedEvent::UpkeepBegan { .. })))
            && end_step < cat
            && cat < copied,
        "the turn's upkeep {upkeep}, the token's creation {original}, the end step {end_step}, \
         the Pride's Cat {cat}, then its copy {copied}"
    );
    *copy
}

/// Rulings 905-917 on PR #1173 (popular-202612-fixtures only), from the
/// board of `flat_v9_round8_popular_fractured_identity_grant`. In execution
/// order:
/// - 1, 2: Fractured Identity exiles the opponent's Mockingbird; the
///   Metamorph copying the receipt-free Elves token, a Bird with flying,
///   holds; with Fractured Identity's publication naming Llanowar Elves as
///   its printing (all else intact) it is refused.
/// - 3, 4: Fractured Identity cast at the plain Elves, then `actor`'s
///   Misdirection retargets it to the Mockingbird (a genuine retarget): the
///   copy holds; with its two target rows exchanged, so the last names the
///   plain Elves while the exile and an earlier row name the Mockingbird, it
///   is refused.
/// - 5 to 8: Esika's Chariot attacks and its trigger's final target is the
///   granted Fractured Identity token: a distinct new Elves token, a Bird
///   with flying, with no receipt. The Metamorph copying it holds, also
///   under B21; with the trigger's final target row naming a crew Green Cat
///   token, or with the Mockingbird's entry application (the grant's
///   original evidence) replaced by an unrelated row, it is refused.
/// - 9: the same Chariot copy, then Lightning Bolt kills the Fractured
///   Identity token (the copy's source departs): the Metamorph copy holds.
/// - 10 to 14: Ocelot Pride, with the city's blessing and a life gain that
///   turn, copies the granted token, which entered that turn, at the end
///   step: the Metamorph copying that copy holds, also under B21; with the
///   turn's only life gain replaced by an unrelated row, with the granted
///   token's creation recorded as a Cat Token (no eligible donor of that
///   definition), or with the Mockingbird's entry application replaced, it
///   is refused.
/// - 15: Fractured Identity exiles the plain Elves and Esika's Chariot
///   copies that plain token: the Metamorph copying the plain copy holds.
/// - 16 to 21 (rulings 918-933, item 2): two Fractured Identity casts the
///   same turn make a plain Elves token and a granted one; Ocelot Pride
///   copies both at the end step: two distinct new Elves tokens, one a Bird
///   with flying, one not. The Metamorph taking the granted copy holds; with
///   that copy's live installed grant cleared (its same-generation install
///   contradicting the retained copy), or with the Mockingbird's entry
///   application (the only grant origin) replaced, it is refused; after the
///   granted copy dies, the retained copy still holds. The Metamorph taking
///   the plain copy holds, also after that copy dies.
/// - 22, 23 (item 3): the opponent's Esika's Chariot makes two Green Cat
///   tokens and its Mockingbird enters as a copy of one (a Green Cat, a Bird
///   with flying). Fractured Identity exiles that Mockingbird and Esika's
///   Chariot copies the granted Green Cat token: the Metamorph taking that
///   distinct copy holds. Fractured Identity on the other, ordinary Green
///   Cat and the Chariot's copy of that plain token: the Metamorph copy
///   holds.
/// - 24 to 26 (rulings 934-945, item 1): on that board before Fractured
///   Identity, the actor's Metamorph copies the plain Green Cat the
///   Mockingbird chose as its model, while the Bird remains: holds; after
///   that Cat dies it still holds (the Mockingbird's own grant is no
///   observation of its model); with the Metamorph's recorded copy and its
///   live install both given the Mockingbird's grant it is refused.
/// - 27 to 30 (item 2): label 5's Chariot game; Lightning Bolt kills the
///   original Fractured Identity token, then Ocelot Pride copies the
///   Chariot's output, the only eligible Elves that turn, into a distinct
///   granted token, and no record names the Chariot's output as a copy
///   source. The Metamorph taking the Pride's output holds while the
///   Chariot's output remains, and, on another branch, after it dies too;
///   there, with the Chariot trigger's final target row naming a crew Cat or
///   the Mockingbird's entry application replaced, it is refused.
///
/// Every check runs and prints its verdict (thirty); the test fails at the
/// end on any wrong one.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round8_popular_inherited_grant() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let elves_def = card("Llanowar Elves");
    let row_where = |game: &GameState, test: &dyn Fn(&serde_json::Value) -> bool| {
        (0..game.engine.event_history.len())
            .find(|&at| {
                test(&serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap())
            })
            .expect("the evidence row")
    };
    let cast_identity = |game: &GameState, spell: ObjectId| {
        game.engine
            .event_history
            .iter()
            .find_map(|event| match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == spell => {
                    Some(receipt.stack_item_id)
                }
                _ => None,
            })
            .expect("the cast's published identity")
    };
    let marks = |game: &GameState, identity: crate::ids::StackItemId| {
        (0..game.engine.event_history.len())
            .filter_map(|at| match game.engine.event_history.get(at) {
                Some(CommittedEvent::Targeted {
                    target,
                    targeting_stack_item,
                    ..
                }) if *targeting_stack_item == identity => Some((at, *target)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (board, [elves, bird, fractured]) = mockingbird_elves_v1(actor);
    let applied = row_where(&board, &|row| {
        row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"]["object"].as_u64()
            == Some(u64::from(bird.0))
    });
    let missing: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, applied, |row| {
            *row = serde_json::json!({"LifeGain": {"player": 1, "amount": 0}});
        })
    };

    // 1, 2: the publication.
    let mut granted = board.clone();
    let token = fractured_identity_token_v1(&mut granted, actor, fractured, bird, None);
    assert!(
        bird_granted_v1(&granted, token),
        "the Elves token inherited the grant: a Bird with flying"
    );
    let publication = row_where(&granted, &|row| {
        row["PublishedCastIdentityV1"]["receipt"]["spell"].as_u64() == Some(u64::from(fractured.0))
    });
    let printing = serde_json::to_value(granted.engine.event_history.get(publication).unwrap())
        .unwrap()["PublishedCastIdentityV1"]["receipt"]["public_identity"]
        .clone();
    assert_eq!(
        printing,
        serde_json::json!({"Known": {"card_def": card("Fractured Identity")}}),
        "Fractured Identity published its printing"
    );
    let other_printing: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, publication, |row| {
            row["PublishedCastIdentityV1"]["receipt"]["public_identity"]["Known"]["card_def"] =
                elves_def.into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "Fractured Identity copied the opponent's Mockingbird: its publication",
        &reanimated_v1(&granted, actor, token),
        &[(
            "Fractured Identity's publication naming Llanowar Elves as its printing",
            other_printing,
        )],
    );

    // 3, 4: a genuine retarget, then its target rows exchanged.
    let mut retargeted = board.clone();
    let moved = fractured_identity_token_v1(&mut retargeted, actor, fractured, elves, Some(bird));
    let identity = cast_identity(&retargeted, fractured);
    let rows = marks(&retargeted, identity);
    let (Some(&(original, named_first)), Some(&(last, named_last))) = (rows.first(), rows.last())
    else {
        panic!("Fractured Identity's target rows: {rows:?}");
    };
    assert!(
        bird_granted_v1(&retargeted, moved)
            && original < last
            && named_first == elves
            && named_last == bird,
        "the original target row names the plain Elves, the retarget row the Mockingbird: \
         {rows:?}"
    );
    let exchanged: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_rows_exchanged_v1(game, original, last);
    finished_verdicts_v1(
        &mut wrong,
        "Misdirection retargeted Fractured Identity from the plain Elves to the Mockingbird",
        &reanimated_v1(&retargeted, actor, moved),
        &[(
            "Fractured Identity's first and last target rows exchanged, the last naming the \
             plain Elves",
            exchanged,
        )],
    );

    // 5 to 8: Esika's Chariot copies the granted token.
    let mut chariot_game = granted.clone();
    let chariot = chariot_attack_copying_v1(&mut chariot_game, actor, token);
    let copies: Vec<ObjectId> = token_copies_v1(&chariot_game, actor, elves_def)
        .into_iter()
        .filter(|&copy| copy != token)
        .collect();
    let [copy] = copies.as_slice() else {
        panic!("one Chariot copy: {copies:?}");
    };
    let copy = *copy;
    let attack = row_where(&chariot_game, &|row| {
        row["DeclaredAttacker"]["source"].as_u64() == Some(u64::from(chariot.0))
    });
    let marker = targeted_after_v1(&chariot_game, attack, token);
    let created = row_where(&chariot_game, &|row| {
        row["CreateToken"]["object"].as_u64() == Some(u64::from(copy.0))
    });
    let trigger = match chariot_game.engine.event_history.get(marker) {
        Some(CommittedEvent::Targeted {
            targeting_stack_item,
            ..
        }) => *targeting_stack_item,
        other => panic!("the Chariot trigger's target row: {other:?}"),
    };
    assert!(
        attack < marker
            && marker < created
            && marks(&chariot_game, trigger).last() == Some(&(marker, token))
            && bird_granted_v1(&chariot_game, copy)
            && token_receipts_v1(&chariot_game).is_empty(),
        "the attack, the trigger's final target row naming the granted token, then the distinct \
         new token, a Bird with flying, with no receipt"
    );
    let cat = token_copies_v1(&chariot_game, actor, card("Green Cat Token"))[0];
    let cat_target: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let link = live_link_v1(game, cat);
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["target"] = link.object.0.into();
            row["Targeted"]["target_zone_change_count"] = link.zone_change_count.into();
        })
    };
    let finished = reanimated_v1(&chariot_game, actor, copy);
    let label = "Esika's Chariot copied the Fractured Identity token";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            (
                "the Chariot trigger's final target row naming a crew Green Cat token",
                cat_target,
            ),
            (
                "the Mockingbird's entry application replaced by an unrelated row",
                missing,
            ),
        ],
    );
    finished_relabeled_verdict_v1(&mut wrong, label, actor, &finished);

    // 9: the copy's source departs before the Metamorph copies it.
    let departed = continued_v1(&chariot_game, |game| {
        let bolt = put(game, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(game, actor, &[(ManaColor::R, 1)]);
        cast_v1(game, bolt, &[Target::Object(token)]);
        settle_choosing_v1(game, None);
        if game.objects.get(token).zone == Zone::Battlefield {
            return Err("setup: the Fractured Identity token survived".into());
        }
        reanimate_metamorph_copying_v1(game, actor, copy);
        Ok(())
    });
    finished_verdicts_v1(
        &mut wrong,
        "Esika's Chariot copied the Fractured Identity token, then Lightning Bolt killed that \
         token",
        &departed,
        &[],
    );

    // 10 to 14: Ocelot Pride copies the granted token at the end step.
    let mut pride_game = granted.clone();
    let pride_copy = pride_copying_v1(&mut pride_game, actor, token);
    assert!(
        bird_granted_v1(&pride_game, pride_copy) && token_receipts_v1(&pride_game).is_empty(),
        "the Pride's copy is a Bird with flying, with no receipt"
    );
    let token_created = row_where(&pride_game, &|row| {
        row["CreateToken"]["object"].as_u64() == Some(u64::from(token.0))
    });
    let gain = (token_created..pride_game.engine.event_history.len())
        .find(|&at| {
            matches!(pride_game.engine.event_history.get(at),
                Some(CommittedEvent::LifeGain { player, amount }) if *player == actor && *amount > 0)
        })
        .expect("the turn's life gain");
    let no_gain: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, gain, |row| {
            *row = serde_json::json!({"LifeGain": {"player": 1, "amount": 0}});
        })
    };
    let created_cat: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, token_created, |row| {
            row["CreateToken"]["token_def"] = card("Cat Token").into();
        })
    };
    let finished = reanimated_v1(&pride_game, actor, pride_copy);
    let label = "Ocelot Pride copied the Fractured Identity token at the end step";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            (
                "the turn's only life gain replaced by an unrelated row",
                no_gain,
            ),
            (
                "the granted token's creation recorded as a Cat Token",
                created_cat,
            ),
            (
                "the Mockingbird's entry application replaced by an unrelated row",
                missing,
            ),
        ],
    );
    finished_relabeled_verdict_v1(&mut wrong, label, actor, &finished);

    // 15: an unchanged plain copy.
    let mut plain = board.clone();
    let plain_token = fractured_identity_token_v1(&mut plain, actor, fractured, elves, None);
    chariot_attack_copying_v1(&mut plain, actor, plain_token);
    let plain_copies: Vec<ObjectId> = token_copies_v1(&plain, actor, elves_def)
        .into_iter()
        .filter(|&copy| copy != plain_token)
        .collect();
    let [plain_copy] = plain_copies.as_slice() else {
        panic!("one Chariot copy of the plain token: {plain_copies:?}");
    };
    assert!(
        !bird_granted_v1(&plain, plain_token) && !bird_granted_v1(&plain, *plain_copy),
        "the plain token and its copy have no grant"
    );
    finished_verdicts_v1(
        &mut wrong,
        "Esika's Chariot copied the plain Fractured Identity token",
        &reanimated_v1(&plain, actor, *plain_copy),
        &[],
    );

    // 16 to 21: Ocelot Pride copies a plain and a granted Elves token.
    let killed = |game: &GameState, victim: ObjectId| {
        continued_v1(game, |game| {
            let bolt = put(game, actor, "Lightning Bolt", Zone::Hand);
            add_mana_v1(game, actor, &[(ManaColor::R, 1)]);
            cast_v1(game, bolt, &[Target::Object(victim)]);
            settle_choosing_v1(game, None);
            if game.objects.get(victim).zone == Zone::Battlefield {
                return Err("setup: the copy survived Lightning Bolt".into());
            }
            Ok(())
        })
    };
    let mut mixed = board.clone();
    let second = put(&mut mixed, actor, "Fractured Identity", Zone::Hand);
    let plain_input = fractured_identity_token_v1(&mut mixed, actor, fractured, elves, None);
    let granted_input = fractured_identity_token_v1(&mut mixed, actor, second, bird, None);
    let copies = pride_copies_v1(&mut mixed, actor, &[plain_input, granted_input]);
    let (granted_copies, plain_copies): (Vec<ObjectId>, Vec<ObjectId>) = copies
        .iter()
        .copied()
        .partition(|&copy| bird_granted_v1(&mixed, copy));
    let ([granted_copy], [plain_copy]) = (granted_copies.as_slice(), plain_copies.as_slice())
    else {
        panic!("one granted and one plain Pride copy: {copies:?}");
    };
    let (granted_copy, plain_copy) = (*granted_copy, *plain_copy);
    assert!(
        bird_granted_v1(&mixed, granted_input)
            && !bird_granted_v1(&mixed, plain_input)
            && ![plain_input, granted_input].contains(&granted_copy)
            && ![plain_input, granted_input].contains(&plain_copy)
            && token_receipts_v1(&mixed).is_empty(),
        "two distinct new Elves tokens from the Pride, one a Bird with flying, one not, no receipt"
    );
    let cleared: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let mut altered = game.clone();
        altered
            .eternal_v1
            .as_mut()
            .and_then(|eternal| {
                eternal
                    .c8b
                    .copy_mods
                    .iter_mut()
                    .find(|(link, _)| link.object == granted_copy)
            })
            .expect("the granted copy's installed modifications")
            .1
            .creature_grant_v1 = Default::default();
        altered
    };
    let finished = reanimated_v1(&mixed, actor, granted_copy);
    let label =
        "Ocelot Pride copied a plain and a granted Elves token; the Metamorph took the granted copy";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            ("the granted copy's live installed grant cleared", cleared),
            (
                "the Mockingbird's entry application replaced by an unrelated row",
                missing,
            ),
        ],
    );
    let departed = match &finished {
        Ok(game) => killed(game, granted_copy),
        Err(reason) => Err(format!("not reached: {reason}")),
    };
    finished_verdicts_v1(
        &mut wrong,
        &format!("{label}, which then died"),
        &departed,
        &[],
    );
    let finished = reanimated_v1(&mixed, actor, plain_copy);
    let label =
        "Ocelot Pride copied a plain and a granted Elves token; the Metamorph took the plain copy";
    finished_verdicts_v1(&mut wrong, label, &finished, &[]);
    let departed = match &finished {
        Ok(game) => killed(game, plain_copy),
        Err(reason) => Err(format!("not reached: {reason}")),
    };
    finished_verdicts_v1(
        &mut wrong,
        &format!("{label}, which then died"),
        &departed,
        &[],
    );

    // 22, 23: a granted Green Cat token, then an ordinary one.
    let cat_def = card("Green Cat Token");
    let (cat_board, [ordinary, cat_bird, cat_fractured]) = mockingbird_cat_v1(actor);
    let chariot_cat_copy = |game: &mut GameState, token: ObjectId| {
        chariot_attack_copying_v1(game, actor, token);
        let history = &game.engine.event_history;
        let copy = (0..history.len())
            .rev()
            .find_map(|at| match history.get(at) {
                Some(CommittedEvent::CreateToken {
                    object,
                    token_def,
                    controller,
                    ..
                }) if *token_def == cat_def && *controller == actor => Some(*object),
                _ => None,
            })
            .expect("the Chariot's copy");
        assert!(
            copy != token && token_receipts_v1(game).is_empty(),
            "a distinct Chariot copy of the Green Cat token, with no receipt"
        );
        copy
    };
    let mut cat_granted = cat_board.clone();
    let cat_token =
        fractured_identity_token_v1(&mut cat_granted, actor, cat_fractured, cat_bird, None);
    let cat_copy = chariot_cat_copy(&mut cat_granted, cat_token);
    assert!(
        cat_granted.objects.get(cat_token).card_def == cat_def
            && bird_granted_v1(&cat_granted, cat_token)
            && bird_granted_v1(&cat_granted, cat_copy),
        "a granted Green Cat token and its Chariot copy, both Birds with flying"
    );
    finished_verdicts_v1(
        &mut wrong,
        "Esika's Chariot copied the Fractured Identity Green Cat token of the opponent's \
         Mockingbird",
        &reanimated_v1(&cat_granted, actor, cat_copy),
        &[],
    );
    let mut cat_plain = cat_board.clone();
    let ordinary_token =
        fractured_identity_token_v1(&mut cat_plain, actor, cat_fractured, ordinary, None);
    let ordinary_copy = chariot_cat_copy(&mut cat_plain, ordinary_token);
    assert!(
        !bird_granted_v1(&cat_plain, ordinary_token) && !bird_granted_v1(&cat_plain, ordinary_copy),
        "the ordinary Green Cat token and its Chariot copy have no grant"
    );
    finished_verdicts_v1(
        &mut wrong,
        "Esika's Chariot copied the Fractured Identity token of the opponent's ordinary Green Cat",
        &reanimated_v1(&cat_plain, actor, ordinary_copy),
        &[],
    );

    // 24 to 26: the Mockingbird's own grant is no observation of its model.
    let model_row = row_where(&cat_board, &|row| {
        row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"]["object"].as_u64()
            == Some(u64::from(cat_bird.0))
    });
    let bird_entry = serde_json::to_value(cat_board.engine.event_history.get(model_row).unwrap())
        .unwrap()["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]
        .clone();
    let model = ObjectId(
        u32::try_from(bird_entry["donor"]["object"].as_u64().expect("the model")).unwrap(),
    );
    assert!(
        model != ordinary
            && model != cat_bird
            && cat_board.objects.get(model).v4.is_token
            && cat_board.objects.get(model).card_def == cat_def
            && !bird_granted_v1(&cat_board, model)
            && bird_granted_v1(&cat_board, cat_bird)
            && bird_entry["donor"]["zone_change_count"].as_u64()
                == Some(u64::from(cat_board.objects.get(model).zone_change_count)),
        "the Mockingbird's model: the first Green Cat token, plain, at its live generation"
    );
    let metamorph_copy_of = |game: &GameState, donor: ObjectId| {
        (0..game.engine.event_history.len())
            .rev()
            .find_map(|at| {
                let row = serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap();
                let copied = &row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"];
                (copied["copy"]["copied"]["source"].as_u64() == Some(u64::from(donor.0))).then(
                    || {
                        let entrant = copied["entrant"]["source"].as_u64().unwrap();
                        (at, ObjectId(u32::try_from(entrant).unwrap()))
                    },
                )
            })
            .expect("the Metamorph's copy record")
    };
    let model_copy = reanimated_v1(&cat_board, actor, model);
    let label = "the actor's Metamorph copied the plain Green Cat the opponent's Mockingbird \
                 chose as its model";
    finished_verdicts_v1(&mut wrong, label, &model_copy, &[]);
    let model_died = match &model_copy {
        Ok(game) => {
            let (_, metamorph) = metamorph_copy_of(game, model);
            assert!(
                metamorph != model
                    && game.objects.get(metamorph).card_def == cat_def
                    && !bird_granted_v1(game, metamorph)
                    && !bird_granted_v1(game, model)
                    && bird_granted_v1(game, cat_bird),
                "a plain Metamorph copy of the plain model, the Bird still granted"
            );
            // Rulings 946-957, item 3: this continuation's own Bolt sequence,
            // read at the first return after the Cat leaves, before idle is
            // assumed or a panic classified. A retained refusal there is the
            // verdict's reason.
            let departure = |game: &GameState, after: &str| -> Result<(), String> {
                let retained =
                    crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained(game);
                let abilities = crate::event::validate_copied_token_abilities_v1(game);
                let checkpoint =
                    crate::linked_aura_operation_v1::entry_checkpoint_in_flight_v1(game);
                println!(
                    "label 25: the Cat left at the return of {after}: zone {:?}, retained check \
                     {retained:?}, copied token abilities {abilities:?}, entry checkpoint in \
                     flight {checkpoint}",
                    game.objects.get(model).zone
                );
                retained.map_err(|error| {
                    format!("the retained check refused the Cat's departure: {error}")
                })
            };
            continued_v1(game, |game| {
                let bolt = put(game, actor, "Lightning Bolt", Zone::Hand);
                add_mana_v1(game, actor, &[(ManaColor::R, 1)]);
                cast_v1(game, bolt, &[Target::Object(model)]);
                let mut departed = false;
                for _ in 0..400 {
                    let decision = engine::advance_until_decision(game);
                    if game.objects.get(model).zone != Zone::Battlefield {
                        departure(game, "an advance")?;
                        departed = true;
                        break;
                    }
                    if matches!(decision, Decision::Halted { .. }) {
                        return Err(format!("setup: halted before the Cat left: {decision:?}"));
                    }
                    if let Err(error) = engine::step(game, first_answer_v1(&decision)) {
                        return Err(format!("setup: {error}"));
                    }
                    if game.objects.get(model).zone != Zone::Battlefield {
                        departure(game, "a step")?;
                        departed = true;
                        break;
                    }
                }
                if !departed {
                    return Err("setup: the Cat never left".into());
                }
                settle_choosing_v1(game, None);
                if game.objects.get(model).zone == Zone::Battlefield
                    || game.objects.get(cat_bird).zone != Zone::Battlefield
                    || game.objects.get(metamorph).zone != Zone::Battlefield
                {
                    return Err(
                        "setup: the Cat did not leave, or the Bird or Metamorph left".into(),
                    );
                }
                Ok(())
            })
        }
        Err(reason) => Err(format!("not reached: {reason}")),
    };
    let label = format!("{label}, which then died");
    finished_verdicts_v1(&mut wrong, &label, &model_died, &[]);
    // Rulings 946-957, items 1 and 2: the plain Cat's copy records no values
    // (the menu keeps only nondefault ones); the edit gives the prepared and
    // final Metamorph rows the same complete values, the Bird's own (the Cat's
    // definition and face with exactly the grant and its subtype), and the
    // live install those modifications. `installed_values_match` must accept
    // it, so `validate_completed_copy` (true on the genuine game) is the check
    // that refuses it.
    let bird_values = bird_entry["values"].clone();
    let mut grant_keys: Vec<&String> = bird_values["mods"]
        .as_object()
        .map(|mods| mods.keys().collect())
        .unwrap_or_default();
    grant_keys.sort();
    assert!(
        bird_values["card_def"].as_u64() == Some(u64::from(cat_def))
            && bird_values["face_index"].as_u64() == Some(0)
            && bird_values["copied_end_step_sacrifices_v1"].as_u64() == Some(0)
            && bird_values["copied_nightmare_v1"].as_bool() == Some(false)
            && bird_values["prototyped"].as_bool() == Some(false)
            && grant_keys == ["added_subtypes", "creature_grant_v1"],
        "the Bird's values: the Cat's definition and face with exactly the grant and its \
         subtype: {bird_values}"
    );
    let metamorph_record = |game: &GameState, row: usize| match game.engine.event_history.get(row) {
        Some(CommittedEvent::MeddlingMageEntryV1 { journal }) => match journal.as_ref() {
            crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1::MetamorphCopied {
                entry_history_index,
                entrant,
                copy,
            } => (*entry_history_index, *entrant, copy.clone()),
            other => panic!("not a Metamorph copy record: {other:?}"),
        },
        other => panic!("not a Metamorph copy record: {other:?}"),
    };
    let with_grant = |game: &GameState| {
        let (row, metamorph) = metamorph_copy_of(game, model);
        let copy = serde_json::to_value(game.engine.event_history.get(row).unwrap()).unwrap()
            ["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]
            .clone();
        let prepared =
            usize::try_from(copy["prepared_at"].as_u64().expect("the prepared receipt")).unwrap();
        let prepared_copy = serde_json::to_value(game.engine.event_history.get(prepared).unwrap())
            .unwrap()["MeddlingMageEntryV1"]["journal"]["NoncastCopyPrepared"]["copy"]
            .clone();
        assert!(
            copy["values"].is_null()
                && prepared_copy == copy
                && metamorph_record(game, row).0 == prepared + 1
                && row == prepared + 2,
            "the genuine plain copy: the prepared and final rows equal, without values, around \
             the entry: {copy}"
        );
        let mut altered = with_history_row_v1(game, prepared, |prepared_row| {
            prepared_row["MeddlingMageEntryV1"]["journal"]["NoncastCopyPrepared"]["copy"]
                ["values"] = bird_values.clone();
        });
        altered = with_history_row_v1(&altered, row, |final_row| {
            final_row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["values"] =
                bird_values.clone();
        });
        let installed: crate::eternal_cube_c8b_v1::C8bCopyModsV1 =
            serde_json::from_value(bird_values["mods"].clone()).unwrap();
        let link = live_link_v1(&altered, metamorph);
        let c8b = &mut altered.eternal_v1.as_mut().expect("the eternal state").c8b;
        match c8b.copy_mods.iter_mut().find(|(host, _)| *host == link) {
            Some(entry) => entry.1 = installed,
            None => c8b.copy_mods.push((link, installed)),
        }
        (altered, row)
    };
    let given_label = format!(
        "{label}: the Metamorph's recorded copy and its live install given the Mockingbird's grant"
    );
    match &model_died {
        Ok(game) => {
            let (altered, row) = with_grant(game);
            let (entry, _, genuine) = metamorph_record(game, row);
            let (altered_entry, entrant, granted) = metamorph_record(&altered, row);
            let genuine_valid =
                crate::copy_entry_v1::validate_completed_copy(game, &genuine, entry);
            let installed =
                crate::copy_entry_v1::installed_values_match(&altered, entrant, &granted);
            let altered_valid =
                crate::copy_entry_v1::validate_completed_copy(&altered, &granted, altered_entry);
            println!(
                "label 26: validate_completed_copy genuine {genuine_valid}, altered \
                 {altered_valid}; installed_values_match altered {installed}"
            );
            if genuine_valid && installed && !altered_valid && altered_entry == entry {
                verdict_v1(&mut wrong, &given_label, &altered, true);
            } else {
                let line = format!(
                    "WRONG {given_label}: not isolated: validate_completed_copy genuine \
                     {genuine_valid}, altered {altered_valid}; installed_values_match altered \
                     {installed}"
                );
                println!("{line}");
                wrong.push(line);
            }
        }
        Err(reason) => {
            let line = format!("WRONG {given_label}: not reached: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }

    // 27 to 30: a departed Chariot intermediate copied by Ocelot Pride.
    let names_as_source = |game: &GameState, object: ObjectId| {
        game.engine.event_history.iter().any(|event| {
            let row = serde_json::to_value(event).unwrap();
            let journal = &row["CopyEntryProvenanceV1"]["journal"];
            ["EntryCopyApplied", "TokenCopyCreated"]
                .iter()
                .any(|kind| journal[kind]["donor"]["object"].as_u64() == Some(u64::from(object.0)))
                || journal["SaheeliApplied"]["model"]["object"].as_u64()
                    == Some(u64::from(object.0))
                || row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["copied"]
                    ["source"]
                    .as_u64()
                    == Some(u64::from(object.0))
        })
    };
    let mut relay = chariot_game.clone();
    let bolt = put(&mut relay, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut relay, actor, &[(ManaColor::R, 1)]);
    cast_v1(&mut relay, bolt, &[Target::Object(token)]);
    settle_choosing_v1(&mut relay, None);
    assert_ne!(
        relay.objects.get(token).zone,
        Zone::Battlefield,
        "the original Fractured Identity token died"
    );
    let relayed = pride_copying_v1(&mut relay, actor, copy);
    assert!(
        relayed != copy
            && relayed != token
            && bird_granted_v1(&relay, relayed)
            && bird_granted_v1(&relay, copy)
            && token_receipts_v1(&relay).is_empty()
            && !names_as_source(&relay, copy),
        "the Pride's distinct granted output; no record names the Chariot's output as a source"
    );
    finished_verdicts_v1(
        &mut wrong,
        "Ocelot Pride copied the Chariot's output after the first source died; the Metamorph \
         took the Pride's output",
        &reanimated_v1(&relay, actor, relayed),
        &[],
    );
    let gone = continued_v1(&relay, |game| {
        let bolt = put(game, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(game, actor, &[(ManaColor::R, 1)]);
        cast_v1(game, bolt, &[Target::Object(copy)]);
        settle_choosing_v1(game, None);
        if game.objects.get(copy).zone == Zone::Battlefield || names_as_source(game, copy) {
            return Err("setup: the Chariot's output survived or is named as a source".into());
        }
        reanimate_metamorph_copying_v1(game, actor, relayed);
        Ok(())
    });
    finished_verdicts_v1(
        &mut wrong,
        "Ocelot Pride copied the Chariot's output after the first source died; that output died \
         too, then the Metamorph took the Pride's output",
        &gone,
        &[
            (
                "the Chariot trigger's final target row naming a crew Green Cat token",
                cat_target,
            ),
            (
                "the Mockingbird's entry application replaced by an unrelated row",
                missing,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// As `pride_copying_v1`, for `inputs`, tokens of one definition that
/// entered the same turn: asserts each was created after that turn's
/// upkeep, then the end step, the Pride's Cat, and each new copy after it;
/// returns the new tokens of that definition, one per input.
#[cfg(feature = "popular-202612-fixtures")]
fn pride_copies_v1(state: &mut GameState, actor: PlayerId, inputs: &[ObjectId]) -> Vec<ObjectId> {
    let definition = state.objects.get(inputs[0]).card_def;
    let cat_def = crate::card_def::card_id_by_name("Cat Token").unwrap();
    let before = token_copies_v1(state, actor, definition);
    put(state, actor, "Ocelot Pride", Zone::Battlefield);
    for _ in 0..9 {
        put(state, actor, "Sol Ring", Zone::Battlefield);
    }
    crate::event::propose_and_commit(state, crate::event::ProposedEvent::life_gain(actor, 1));
    let turn = state.turn;
    run_until_v1(
        state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let copies: Vec<ObjectId> = token_copies_v1(state, actor, definition)
        .into_iter()
        .filter(|copy| !before.contains(copy))
        .collect();
    let history = &state.engine.event_history;
    let created = |object: ObjectId| {
        (0..history.len())
            .find(|&at| {
                matches!(
                    history.get(at),
                    Some(CommittedEvent::CreateToken { object: made, .. }) if *made == object
                )
            })
            .expect("the creation")
    };
    let made: Vec<usize> = inputs.iter().map(|&input| created(input)).collect();
    let (first, last) = (made.iter().min().copied(), made.iter().max().copied());
    let (Some(first), Some(last)) = (first, last) else {
        panic!("no inputs");
    };
    let upkeep = (0..first)
        .rev()
        .find(|&at| matches!(history.get(at), Some(CommittedEvent::UpkeepBegan { .. })))
        .expect("the turn's upkeep");
    let end_step = (last..history.len())
        .find(|&at| {
            matches!(history.get(at), Some(CommittedEvent::BeginningEndStep { active_player, .. })
                if *active_player == actor)
        })
        .expect("the actor's end step");
    let cat = (end_step..history.len())
        .find(|&at| {
            matches!(history.get(at), Some(CommittedEvent::CreateToken { token_def, controller, .. })
                if *token_def == cat_def && *controller == actor)
        })
        .expect("the Pride's Cat");
    assert!(
        copies.len() == inputs.len()
            && upkeep < first
            && !(first..end_step)
                .any(|at| matches!(history.get(at), Some(CommittedEvent::UpkeepBegan { .. })))
            && end_step < cat
            && copies.iter().all(|&copy| created(copy) > cat),
        "inputs created at {made:?} after the upkeep {upkeep}, the end step {end_step}, the \
         Pride's Cat {cat}, then the copies {copies:?}"
    );
    copies
}

/// Rulings 918-933, item 3: the opponent casts Esika's Chariot, whose entry
/// trigger makes two Green Cat tokens, then Mockingbird, which enters as a
/// copy of the first (a Green Cat, a Bird with flying); the game plays on to
/// `actor`'s next main phase, Fractured Identity in hand. Returns the game,
/// the other (ordinary) Green Cat token, the Mockingbird and Fractured
/// Identity.
#[cfg(feature = "popular-202612-fixtures")]
fn mockingbird_cat_v1(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let cat_def = crate::card_def::card_id_by_name("Green Cat Token").unwrap();
    let mut state = ready_v1(actor);
    let chariot = put(&mut state, opponent, "Esika's Chariot", Zone::Hand);
    let bird = put(&mut state, opponent, "Mockingbird", Zone::Hand);
    let fractured = put(&mut state, actor, "Fractured Identity", Zone::Hand);
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == opponent && state.step == Step::Main1 && idle_v1(state, decision)
        },
        |_, _| None,
    );
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::G, 1), (ManaColor::C, 3)],
    );
    cast_v1(&mut state, chariot, &[]);
    settle_choosing_v1(&mut state, None);
    let cats = token_copies_v1(&state, opponent, cat_def);
    let [model, ordinary] = cats.as_slice() else {
        panic!("the Chariot's two Green Cat tokens: {cats:?}");
    };
    let (model, ordinary) = (*model, *ordinary);
    add_mana_v1(&mut state, opponent, &[(ManaColor::U, 1)]);
    cast_v1(&mut state, bird, &[]);
    let chose = std::cell::Cell::new(false);
    run_until_v1(&mut state, idle_v1, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if *source == bird => {
            let candidates =
                crate::copy_entry_v1::creature_candidates(state, live_link_v1(state, bird))?;
            let index = candidates
                .iter()
                .position(|&candidate| candidate == model)?;
            chose.set(true);
            Some(Action::ChooseEffectOption(
                u16::try_from(index + 1).unwrap(),
            ))
        }
        _ => None,
    });
    assert!(
        chose.get() && state.objects.get(bird).card_def == cat_def && bird_granted_v1(&state, bird),
        "the opponent's Mockingbird entered as its Green Cat token, a Bird with flying"
    );
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    (state, [ordinary, bird, fractured])
}

/// Round 9 of PR #1173 (rulings 999-1016, review at ce28b344f): the first
/// history row at or after `from` whose JSON `test` accepts.
fn r9_row_v1(state: &GameState, from: usize, test: impl Fn(&serde_json::Value) -> bool) -> usize {
    (from..state.engine.event_history.len())
        .find(|&at| {
            test(&serde_json::to_value(state.engine.event_history.get(at).unwrap()).unwrap())
        })
        .expect("the evidence row")
}

/// The published cast identity of `spell` and the `Targeted` rows under it
/// (position and target), in history order.
#[cfg(feature = "popular-202612-fixtures")]
fn r9_cast_marks_v1(
    state: &GameState,
    spell: ObjectId,
) -> (crate::ids::StackItemId, Vec<(usize, ObjectId)>) {
    let identity = state
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == spell => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .expect("the cast's published identity");
    let marks = (0..state.engine.event_history.len())
        .filter_map(|at| match state.engine.event_history.get(at) {
            Some(CommittedEvent::Targeted {
                target,
                targeting_stack_item,
                ..
            }) if *targeting_stack_item == identity => Some((at, *target)),
            _ => None,
        })
        .collect();
    (identity, marks)
}

/// `state` with the history row at `at` replaced by an unrelated row.
fn r9_unrelated_row_v1(state: &GameState, at: usize) -> GameState {
    with_history_row_v1(state, at, |row| {
        *row = serde_json::json!({"LifeGain": {"player": 1, "amount": 0}});
    })
}

/// The new token copies of `definition` `actor` controls in `after` and not
/// in `before`: exactly one.
fn r9_new_copy_v1(
    before: &[ObjectId],
    after: &GameState,
    actor: PlayerId,
    definition: u16,
) -> ObjectId {
    let made: Vec<ObjectId> = token_copies_v1(after, actor, definition)
        .into_iter()
        .filter(|token| !before.contains(token))
        .collect();
    let [token] = made.as_slice() else {
        panic!("one new token copy: {made:?}");
    };
    *token
}

/// Reflection of Kiki-Jiki (Fable of the Mirror-Breaker put onto `actor`'s
/// battlefield and transformed) activates its ability, paying {1}, at
/// `target`, and the copy is made. Asserts one new receipt-free token copy
/// and the Reflection's `Tap` row after its `Targeted` row. Returns the
/// Reflection, the copy and the positions of the target row and the tap.
fn r9_reflection_copying_v1(
    state: &mut GameState,
    actor: PlayerId,
    target: ObjectId,
) -> (ObjectId, ObjectId, usize, usize) {
    let definition = state.objects.get(target).card_def;
    let before = token_copies_v1(state, actor, definition);
    let fable = put(
        state,
        actor,
        "Fable of the Mirror-Breaker",
        Zone::Battlefield,
    );
    crate::event::propose_and_commit(
        state,
        crate::event::ProposedEvent::transform_in_place(fable, 1),
    );
    assert!(
        engine::object_has_type(state, fable, crate::card_def::CardType::Creature),
        "Fable of the Mirror-Breaker transformed into Reflection of Kiki-Jiki"
    );
    let from = state.engine.event_history.len();
    add_mana_v1(state, actor, &[(ManaColor::R, 1)]);
    activate_v1(state, fable, 0, &[Target::Object(target)]);
    settle_choosing_v1(state, None);
    let token = r9_new_copy_v1(&before, state, actor, definition);
    let marker = r9_row_v1(state, from, |row| {
        row["Targeted"]["target"].as_u64() == Some(u64::from(target.0))
    });
    let tap = r9_row_v1(state, from, |row| {
        row["Tap"]["object"].as_u64() == Some(u64::from(fable.0))
    });
    assert!(
        token_receipts_v1(state)
            .iter()
            .all(|&(_, named, _)| named != token),
        "no receipt names the Reflection's copy"
    );
    (fable, token, marker, tap)
}

/// Round 9, finding 1. Phantasmal Image starts in the opponent's graveyard.
/// `actor` bestows Springheart Nantuko on Llanowar Elves, animates Creeping
/// Tar Pit and reanimates the opponent's Image, which enters under `actor`'s
/// control as a copy of Tar Pit (a land: `actor`'s landfall), and `actor`
/// pays for the copy of the Elves. The entry row's `controller_before` is
/// the opponent (its graveyard). Returns the game, the Image, the paid copy
/// and the opponent's Wasteland.
fn r9_borrowed_image_v1(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let wasteland = put(&mut state, opponent, "Wasteland", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Graveyard);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let elves_def = state.objects.get(elves).card_def;
    let tar_pit_def = state.objects.get(tar_pit).card_def;
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(elves));
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(elves),
        "Nantuko bestowed on the Elves"
    );
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
    );
    activate_v1(&mut state, tar_pit, 0, &[]);
    settle_choosing_v1(&mut state, None);
    assert!(
        engine::object_has_type(&state, tar_pit, crate::card_def::CardType::Creature),
        "Creeping Tar Pit animated"
    );
    let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
    cast_v1(&mut state, reanimate, &[Target::Object(image)]);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    entry_choosing_v1(&mut state, image, tar_pit, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.iter().any(|item| item.source == nantuko)
    });
    let live = state.objects.get(image);
    assert!(
        live.zone == Zone::Battlefield
            && live.card_def == tar_pit_def
            && live.controller == actor
            && live.owner == opponent,
        "the opponent's Image entered under the actor's control as a copy of Tar Pit"
    );
    let entry = *battlefield_entries_v1(&state, image)
        .last()
        .expect("the Image's entry");
    assert!(
        matches!(
            state.engine.event_history.get(entry),
            Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
                if *controller_before == opponent
        ),
        "the entry row's controller_before is the opponent"
    );
    settle_choosing_v1(&mut state, None);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, create_at)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    assert!(
        *create_at > entry && state.objects.get(*paid).card_def == elves_def,
        "the paid copy of the Elves, created after the Image's entry"
    );
    (state, [image, *paid, wasteland])
}

/// Round 9 (rulings 999-1016), finding 1: the borrowed Image's landfall.
/// - Borrowed 1: while the Image is still a Tar Pit, the Metamorph copying
///   the paid copy holds.
/// - Borrowed 2 and 3: on the opponent's next turn it plays a Forest (a
///   real opposing entry) and its Wasteland makes the Image leave (back to
///   its owner); on `actor`'s next turn, with no further landfall, the
///   Metamorph copying the paid copy holds: Reanimate's resolution put the
///   Image onto the battlefield under `actor`'s control, whatever the
///   entry's `controller_before` and the departed card's controller now.
///   An unexplained Green Insect token for `actor` after it is refused: the
///   opponent's own land entry funds none of `actor`'s outcomes.
/// - Borrowed 4: the genuine game under B21 holds.
///
/// Every check runs and prints its verdict; the test fails at the end on any
/// wrong one.
#[test]
fn flat_v9_round9_eternal_borrowed_image_landfall() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (standing, [image, paid, wasteland]) = r9_borrowed_image_v1(actor);
    finished_verdicts_v1(
        &mut wrong,
        "borrowed 1: the opponent's Image still a Tar Pit under the actor's control",
        &reanimated_v1(&standing, actor, paid),
        &[],
    );
    let departed = continued_v1(&standing, |game| {
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == opponent
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        let forest = put(game, opponent, "Forest", Zone::Hand);
        act_v1(game, Action::PlayLand(forest));
        activate_v1(game, wasteland, 0, &[Target::Object(image)]);
        settle_choosing_v1(game, None);
        let live = game.objects.get(image);
        if live.zone == Zone::Battlefield || live.controller != opponent {
            return Err(format!(
                "setup: the Image did not leave to its owner: {:?}, {:?}",
                live.zone, live.controller
            ));
        }
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        Ok(())
    });
    let finished = departed.and_then(|game| reanimated_v1(&game, actor, paid));
    let unexplained: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let label = "borrowed 2: the opponent played a land and its Wasteland made the Image leave";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[(
            "borrowed 3: an unexplained Green Insect token for the actor after the opponent's \
             own land entry",
            unexplained,
        )],
    );
    finished_b21_verdict_v1(&mut wrong, "borrowed 4: under B21", actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 2 (Eternal route): Reflection of Kiki-Jiki, a
/// receipt-free copy writer. The unattached Nantuko's fallback Insect, the
/// bounce and Bestow onto it (`springheart_on_its_insect_v1`), then a turn
/// later the second landfall and its paid copy of that Insect. Reflection
/// of Kiki-Jiki copies the original Insect (a separate creation run), and
/// the Metamorph copying the paid copy holds: the Reflection's resolution
/// explains that run (two outcomes for two triggers). With the Reflection's
/// `Tap` row replaced by an unrelated row (no source), or its target row
/// naming the Insect's next generation (a wrong target), it is refused.
#[test]
fn flat_v9_round9_eternal_reflection_insect() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    let (_, copy, marker, tap) = r9_reflection_copying_v1(&mut state, actor, insects[0]);
    assert_eq!(
        state.objects.get(copy).card_def,
        insect_def,
        "the Reflection's copy is a Green Insect token"
    );
    let no_source: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, tap);
    let wrong_target: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker, |row| {
            let generation = row["Targeted"]["target_zone_change_count"]
                .as_u64()
                .unwrap();
            row["Targeted"]["target_zone_change_count"] = (generation + 1).into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "reflection: Reflection of Kiki-Jiki copied the original Insect after the paid copy",
        &reanimated_v1(&state, actor, paid),
        &[
            (
                "the Reflection's Tap row replaced by an unrelated row",
                no_source,
            ),
            (
                "the Reflection's target row naming the Insect's next generation",
                wrong_target,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Give a permanent a new definition after its relevant action. The host
/// stays on the battlefield at the same generation throughout the equip.
fn r10_aegis_after_action_v1(game: &mut GameState, actor: PlayerId, host: ObjectId) {
    let link = live_link_v1(game, host);
    let original = game.objects.get(host).card_def;
    let elves = put(game, actor.opponent(), "Llanowar Elves", Zone::Battlefield);
    let borrowed = game.objects.get(elves).card_def;
    assert_ne!(original, borrowed);
    assert_eq!(
        madness_aegis_layer_v1(game, actor, host, elves),
        "played to idle"
    );
    assert_eq!(live_link_v1(game, host), link);
    assert_eq!(game.objects.get(host).zone, Zone::Battlefield);
    assert_eq!(game.objects.get(host).card_def, borrowed);
    assert!(crate::standard_cards_v1::had_card_def(
        game,
        host,
        link.zone_change_count,
        original
    ));
}

#[test]
fn flat_v9_round10_eternal_reflection_before_aegis() {
    let actor = PlayerId::P0;
    let (mut game, insects, definition) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut game, actor);
    let receipts = token_receipts_v1(&game);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("expected one paid copy, got {receipts:?}");
    };
    let (reflection, copy, _, tap) = r9_reflection_copying_v1(&mut game, actor, insects[0]);
    assert_eq!(game.objects.get(copy).card_def, definition);
    r10_aegis_after_action_v1(&mut game, actor, reflection);
    let mut wrong = Vec::new();
    finished_verdicts_v1(
        &mut wrong,
        "Reflection copied the fallback Insect before the Aegis equip",
        &reanimated_v1(&game, actor, *paid),
        &[("the tap removed", &|g| r9_unrelated_row_v1(g, tap))],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

#[test]
fn flat_v9_round10_eternal_vaultborn_before_aegis() {
    let actor = PlayerId::P0;
    let (mut game, token) = vaultborn_token_v1(actor, actor);
    let definition = game.objects.get(token).card_def;
    let tyrant = game.players[actor.index()]
        .graveyard
        .iter()
        .copied()
        .find(|&id| game.objects.get(id).card_def == definition)
        .expect("the original Tyrant after Wrath");
    let old = live_link_v1(&game, tyrant);
    let spell = put(&mut game, actor, "Reanimate", Zone::Hand);
    add_mana_v1(&mut game, actor, &[(ManaColor::B, 1)]);
    cast_v1(&mut game, spell, &[Target::Object(tyrant)]);
    settle_choosing_v1(&mut game, None);
    assert_eq!(
        game.objects.get(tyrant).zone_change_count,
        old.zone_change_count + 1
    );
    r10_aegis_after_action_v1(&mut game, actor, tyrant);
    let mut wrong = Vec::new();
    finished_verdicts_v1(
        &mut wrong,
        "Vaultborn died before its later incarnation wore Aegis",
        &reanimated_v1(&game, actor, token),
        &[("the producer in hand", &|g| {
            with_receipt_part_field_v1(g, token, ("producer", "zone"), serde_json::json!("Hand"))
        })],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

#[test]
fn flat_v9_round10_eternal_unselected_paid_abilities() {
    let actor = PlayerId::P0;
    let (mut game, _, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut game, actor);
    next_turn_landfall_v1(&mut game, actor);
    let receipts = token_receipts_v1(&game);
    let [(_, first, _), (_, second, _)] = receipts.as_slice() else {
        panic!("expected two paid copies, got {receipts:?}");
    };
    reanimate_metamorph_copying_v1(&mut game, actor, *first);
    next_turn_landfall_pending_v1(&mut game, actor);
    let mut wrong = Vec::new();
    verdict_v1(&mut wrong, "unselected paid copy unchanged", &game, false);
    for (field, edit) in [
        ("copied_end_step_sacrifices_v1", serde_json::json!(1)),
        ("copied_nightmare_v1", serde_json::json!(true)),
    ] {
        let altered = with_receipt_part_field_v1(&game, *second, ("values", field), edit);
        verdict_v1(
            &mut wrong,
            &format!("unselected paid copy with altered {field}"),
            &altered,
            true,
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

#[test]
fn flat_v9_round10_eternal_madness_disconnected_bounce() {
    let actor = PlayerId::P0;
    let mut base = ready_v1(actor);
    let imp = put(&mut base, actor, "Kitchen Imp", Zone::Battlefield);
    let copied = reanimated_v1(&base, actor, imp).expect("the retained Imp copy");
    let (_, entry, generation, _) = madness_copy_record_v1(&copied, imp).unwrap();
    let (outcome, aborted) =
        unfunded_madness_attempt_v1(&copied, actor, imp, Some(entry), "bounce");
    assert_eq!(outcome, "held");
    let (game, offer, _) = aborted.unwrap();
    let bounce = (entry + 1..offer).find(|&i| matches!(
        game.engine.event_history.get(i),
        Some(CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Hand, .. }) if *object == imp
    )).expect("the Imp returned to hand before its discard");
    let rewind = |g: &GameState| crate::copy_entry_v1::zone_and_zcc_from(g, imp, entry + 1);
    assert_eq!(rewind(&game), Some((Zone::Battlefield, generation)));
    let altered = with_history_row_v1(&game, bounce, |row| {
        row["ZoneChange"]["to"] = serde_json::json!("Library");
    });
    let mut wrong = Vec::new();
    verdict_v1(&mut wrong, "genuine bounce then discard", &game, false);
    verdict_v1(
        &mut wrong,
        "bounce to library then discard from hand",
        &altered,
        true,
    );
    madness_reading_verdict_v1(
        &mut wrong,
        "rewind across contradictory destinations",
        "no continuous history",
        match rewind(&altered) {
            None => Ok("None".into()),
            Some(pair) => Err(format!("unexpected rewind to {pair:?}")),
        },
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 6: the four-landfall game of round 8's finding 4 (the
/// Metamorph copying the first paid copy, the fourth trigger pending). It
/// holds; the second paid receipt's producer definition alone set to
/// Llanowar Elves, or to Vaultborn Tyrant (another recognized writer), is
/// refused: its actual source and generation are still the Springheart
/// Nantuko's, so the receipt is that writer's and faces its checks.
#[test]
fn flat_v9_round9_eternal_springheart_producer_definition() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let (mut pending, _, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut pending, actor);
    next_turn_landfall_v1(&mut pending, actor);
    let receipts = token_receipts_v1(&pending);
    assert_eq!(receipts.len(), 2, "two paid copies: {receipts:?}");
    reanimate_metamorph_copying_v1(&mut pending, actor, receipts[0].1);
    next_turn_landfall_pending_v1(&mut pending, actor);
    let second = receipts[1].1;
    let elves = card("Llanowar Elves");
    let tyrant = card(crate::eternal_cube_c8b_v1::VAULTBORN_TYRANT);
    let as_elves: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(game, second, ("producer", "card_def"), elves.into())
    };
    let as_tyrant: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_receipt_part_field_v1(game, second, ("producer", "card_def"), tyrant.into())
    };
    let finished: Result<GameState, String> = Ok(pending);
    finished_verdicts_v1(
        &mut wrong,
        "producer definition: four landfalls, the Metamorph copying the first paid copy, the \
         fourth trigger pending",
        &finished,
        &[
            (
                "the second paid receipt's producer definition Llanowar Elves",
                as_elves,
            ),
            (
                "the second paid receipt's producer definition Vaultborn Tyrant",
                as_tyrant,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 7: Vaultborn Tyrant's death copy, owned and borrowed
/// (the opponent's Tyrant reanimated by `actor`: owner and controller
/// differ). Each holds; its receipt's producer zone alone set to the hand,
/// its singleton receipt's copied end-step sacrifice count alone set to one,
/// or its Nightmare flag alone set, is refused: the death row and the
/// token's native ability and Nightmare entries contradict them.
#[test]
fn flat_v9_round9_eternal_vaultborn_receipt() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    for owner in [actor, actor.opponent()] {
        let (state, token) = vaultborn_token_v1(actor, owner);
        let zone: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
            with_receipt_part_field_v1(game, token, ("producer", "zone"), serde_json::json!("Hand"))
        };
        let sacrifice: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
            with_receipt_part_field_v1(
                game,
                token,
                ("values", "copied_end_step_sacrifices_v1"),
                serde_json::json!(1),
            )
        };
        let nightmare: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
            with_receipt_part_field_v1(
                game,
                token,
                ("values", "copied_nightmare_v1"),
                serde_json::json!(true),
            )
        };
        let label = if owner == actor {
            "vaultborn: Vaultborn Tyrant's death copy"
        } else {
            "vaultborn: the opponent's Vaultborn Tyrant, reanimated by the actor, died"
        };
        finished_verdicts_v1(
            &mut wrong,
            label,
            &reanimated_v1(&state, actor, token),
            &[
                ("the receipt's producer zone the hand", zone),
                (
                    "the singleton receipt's copied end-step sacrifice count one",
                    sacrifice,
                ),
                ("the singleton receipt's Nightmare flag", nightmare),
            ],
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 8: round 8's Pride and Image game, then Lightning Bolt
/// targets the Image token after Pride copied it, and it leaves. The
/// native histories still name no copied end-step ability or Nightmare
/// entry for that incarnation (asserted and printed). The Metamorph copying
/// the earlier paid Insect holds; with the Image token's entry application
/// given one copied end-step sacrifice, or the Nightmare flag, each alone,
/// it is refused.
#[test]
fn flat_v9_round9_eternal_departed_image_token_abilities() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (pride_game, earlier, token) = image_token_pride_v1(actor);
    let entry_at = entry_application_row_v1(&pride_game, token, 0);
    let departed = continued_v1(&pride_game, |game| {
        let bolt = put(game, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(game, actor, &[(ManaColor::R, 1)]);
        cast_v1(game, bolt, &[Target::Object(token)]);
        settle_choosing_v1(game, None);
        if game.objects.get(token).zone == Zone::Battlefield {
            return Err("setup: the Image token survived".into());
        }
        let native = game
            .engine
            .event_history
            .iter()
            .filter(|event| match event {
                CommittedEvent::CopiedTokenAbilitiesEnteredV1 { source, .. } => {
                    source.source == token
                }
                CommittedEvent::NightmareCopyEnteredV1 { entry } => entry.source.source == token,
                _ => false,
            })
            .count();
        println!("departed Image token: native ability and Nightmare entries naming it {native}");
        if native != 0 {
            return Err(format!(
                "setup: native entries name the Image token: {native}"
            ));
        }
        Ok(())
    });
    let one_sacrifice: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, entry_at, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]
                ["copied_end_step_sacrifices_v1"] = serde_json::json!(1);
        })
    };
    let nightmare: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, entry_at, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]
                ["copied_nightmare_v1"] = serde_json::json!(true);
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "departed image: Pride copied the Image token, then Lightning Bolt made it leave",
        &departed.and_then(|game| reanimated_v1(&game, actor, earlier)),
        &[
            (
                "the departed Image token's entry application with one copied end-step \
                 sacrifice",
                one_sacrifice,
            ),
            (
                "the departed Image token's entry application with the Nightmare flag",
                nightmare,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// `actor` casts Mockingbird with {U}, which enters as a copy of `model`:
/// a Bird with flying. Returns the Mockingbird.
#[cfg(feature = "popular-202612-fixtures")]
fn r9_mockingbird_copying_v1(state: &mut GameState, actor: PlayerId, model: ObjectId) -> ObjectId {
    let bird = put(state, actor, "Mockingbird", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::U, 1)]);
    cast_v1(state, bird, &[]);
    let chose = std::cell::Cell::new(false);
    run_until_v1(state, idle_v1, |state, decision| match decision {
        Decision::ChooseEffectOption { source, .. } if *source == bird => {
            let candidates =
                crate::copy_entry_v1::creature_candidates(state, live_link_v1(state, bird))?;
            let index = candidates
                .iter()
                .position(|&candidate| candidate == model)?;
            chose.set(true);
            Some(Action::ChooseEffectOption(
                u16::try_from(index + 1).unwrap(),
            ))
        }
        _ => None,
    });
    assert!(
        chose.get()
            && state.objects.get(bird).card_def == state.objects.get(model).card_def
            && bird_granted_v1(state, bird),
        "Mockingbird entered as a copy of its model, a Bird with flying"
    );
    bird
}

/// Cast Three Steps Ahead in copy mode. Leave the stack to the caller.
#[cfg(feature = "popular-202612-fixtures")]
fn cast_three_steps_copy_v1(state: &mut GameState, actor: PlayerId, target: ObjectId) -> ObjectId {
    let steps = put(state, actor, "Three Steps Ahead", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::U, 1), (ManaColor::C, 3)]);
    cast_v1(state, steps, &[]);
    assert!(
        matches!(next_v1(state), Decision::ChooseSpellMode { .. }),
        "Three Steps Ahead asks for its modes"
    );
    act_v1(state, Action::ChooseSpellMode(1));
    match next_v1(state) {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(target)) =>
        {
            act_v1(state, Action::ChooseTarget(Target::Object(target)));
        }
        other => panic!("expected Three Steps Ahead's copy target, got {other:?}"),
    }
    steps
}

/// `actor` casts Three Steps Ahead in copy mode alone ({U} and {3}) at
/// `target`, and it resolves. Returns the one new receipt-free token copy.
#[cfg(feature = "popular-202612-fixtures")]
fn r9_three_steps_copying_v1(
    state: &mut GameState,
    actor: PlayerId,
    target: ObjectId,
) -> (ObjectId, ObjectId) {
    let definition = state.objects.get(target).card_def;
    let before = token_copies_v1(state, actor, definition);
    let steps = cast_three_steps_copy_v1(state, actor, target);
    settle_choosing_v1(state, None);
    let token = r9_new_copy_v1(&before, state, actor, definition);
    assert!(
        token_receipts_v1(state)
            .iter()
            .all(|&(_, named, _)| named != token),
        "no receipt names Three Steps Ahead's copy"
    );
    (steps, token)
}

/// Round 9, finding 2 (Popular route, inherited grant): `actor`'s
/// Mockingbird enters as its Llanowar Elves, and Three Steps Ahead in copy
/// mode copies the Mockingbird: a receipt-free Elves token with the grant.
/// The Metamorph copying it holds, also under B21; with Three Steps Ahead's
/// target row replaced by an unrelated row, naming the plain Elves, or its
/// publication naming Llanowar Elves as its printing, it is refused.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9_popular_three_steps_ahead_grant() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let elves_def = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let bird = r9_mockingbird_copying_v1(&mut state, actor, elves);
    let (steps, token) = r9_three_steps_copying_v1(&mut state, actor, bird);
    assert!(
        bird_granted_v1(&state, token),
        "Three Steps Ahead's copy of the Mockingbird is a Bird with flying"
    );
    let (_, marks) = r9_cast_marks_v1(&state, steps);
    let [(marker, named)] = marks.as_slice() else {
        panic!("one target row: {marks:?}");
    };
    assert_eq!(*named, bird, "Three Steps Ahead targeted the Mockingbird");
    let marker = *marker;
    let publication = r9_row_v1(&state, 0, |row| {
        row["PublishedCastIdentityV1"]["receipt"]["spell"].as_u64() == Some(u64::from(steps.0))
    });
    let no_target: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, marker);
    let plain_target: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let link = live_link_v1(game, elves);
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["target"] = link.object.0.into();
            row["Targeted"]["target_zone_change_count"] = link.zone_change_count.into();
        })
    };
    let other_printing: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, publication, |row| {
            row["PublishedCastIdentityV1"]["receipt"]["public_identity"]["Known"]["card_def"] =
                elves_def.into();
        })
    };
    let finished = reanimated_v1(&state, actor, token);
    let label = "three steps: Three Steps Ahead copied the actor's Mockingbird";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            (
                "Three Steps Ahead's target row replaced by an unrelated row",
                no_target,
            ),
            (
                "Three Steps Ahead's target row naming the plain Elves",
                plain_target,
            ),
            (
                "Three Steps Ahead's publication naming Llanowar Elves as its printing",
                other_printing,
            ),
        ],
    );
    finished_relabeled_verdict_v1(&mut wrong, label, actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The spell copying the Insect has a target row but no token receipt.
/// That target is a Kitchen Imp under Saheeli in the witness, a Mind
/// Stone in the control. In both games Coating targets the same Imp,
/// which is then bounced, discarded to Looting and offered for Madness.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round10_popular_madness_after_copying_saheelis_host() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    for is_host in [false, true] {
        let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
        next_turn_landfall_v1(&mut state, actor);
        let receipts = token_receipts_v1(&state);
        let &[(_, paid, _)] = receipts.as_slice() else {
            panic!("one paid Insect: {receipts:?}");
        };
        let imp = put(&mut state, actor, "Kitchen Imp", Zone::Battlefield);
        let generation = state.objects.get(imp).zone_change_count;
        let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
        let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
        let saheeli = put(
            &mut state,
            actor,
            "Saheeli, Sublime Artificer",
            Zone::Battlefield,
        );
        crate::planeswalker_v1::add_loyalty_counters(&mut state, saheeli, 5);
        activate_v1(&mut state, coating, 0, &[Target::Object(imp)]);
        settle_choosing_v1(&mut state, None);
        assert!(engine::object_has_type(
            &state,
            imp,
            crate::card_def::CardType::Artifact
        ));
        let host = if is_host { imp } else { stone };
        saheeli_copy_v1(&mut state, saheeli, host, insects[0]);
        let (steps, copied) = r9_three_steps_copying_v1(&mut state, actor, host);
        let (_, marks) = r9_cast_marks_v1(&state, steps);
        let &[(marker, target)] = marks.as_slice() else {
            panic!("one target: {marks:?}");
        };
        assert_eq!(target, host);
        assert_eq!(state.objects.get(copied).card_def, insect_def);
        assert_eq!(token_receipts_v1(&state).len(), 1);
        let label = if is_host {
            "copied Imp"
        } else {
            "unrelated Imp"
        };
        finished_verdicts_v1(
            &mut wrong,
            &format!("{label} before the bounce"),
            &reanimated_v1(&state, actor, paid),
            &[],
        );

        let (exiled, offer) = kitchen_imp_madness_offer_v1(&mut state, actor, imp, false);
        assert_eq!(exiled, generation + 2);
        assert_eq!(state.players[actor.index()].mana_pool, [0; 6]);
        act_v1(&mut state, Action::ChooseMadnessCast(true));
        let live = state.objects.get(imp);
        assert_eq!(
            (live.zone, live.zone_change_count),
            (Zone::Stack, exiled + 1)
        );
        assert!(state
            .engine
            .pending_cast
            .as_ref()
            .is_some_and(|cast| cast.spell == imp));
        settle_choosing_v1(&mut state, None);
        let live = state.objects.get(imp);
        assert_eq!(
            (live.zone, live.zone_change_count),
            (Zone::Graveyard, generation + 4)
        );
        assert!(zone_changes_of_v1(&state, imp, offer).is_empty());
        assert_eq!(casts_of_v1(&state, imp, offer), 0);
        let (rows, harvester) = madness_rollbacks_v1(&state, imp);
        assert_eq!(harvester, 0);
        if is_host {
            let evidence = match rows.as_slice() {
                [(at, Zone::Graveyard, restored)]
                    if *at >= offer && *restored == generation + 4 =>
                {
                    madness_rewinds_v1(
                        &state,
                        imp,
                        &[
                            ("offer", offer, (Zone::Exile, exiled)),
                            ("target", marker + 1, (Zone::Battlefield, generation)),
                        ],
                    )
                    .map(|()| format!("one reversal at {at}, both rewinds hold"))
                }
                _ => Err(format!("unexpected reversals {rows:?}")),
            };
            madness_reading_verdict_v1(
                &mut wrong,
                label,
                "one reversal for the copied host",
                evidence,
            );
        } else {
            assert!(
                rows.is_empty(),
                "targeting the Imp alone records no reversal"
            );
        }

        let finished = reanimated_v1(&state, actor, paid);
        let missing: &dyn Fn(&GameState) -> GameState =
            &|game| match madness_rollbacks_v1(game, imp).0.as_slice() {
                [(at, _, _)] => r9_unrelated_row_v1(game, *at),
                _ => game.clone(),
            };
        let edits = [("without the reversal", missing)];
        finished_verdicts_v1(
            &mut wrong,
            label,
            &finished,
            if is_host { &edits } else { &[] },
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Both copies have the same target. The spell produces its token and
/// leaves the stack before the attack trigger produces the other one.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round10_popular_three_steps_in_response_to_chariot() {
    let actor = PlayerId::P0;
    let (mut state, [paid, chariot, insect, _], insect_def, before) =
        chariot_waiting_to_copy_v1(actor);
    let attack = row_where(&state, &|row| {
        row["DeclaredAttacker"]["source"].as_u64() == Some(u64::from(chariot.0))
    });
    let trigger = targeted_after_v1(&state, attack, insect);
    let steps = cast_three_steps_copy_v1(&mut state, actor, insect);
    run_until_v1(
        &mut state,
        |state, decision| state.step == Step::Main2 && idle_v1(state, decision),
        |_, _| None,
    );
    let (identity, marks) = r9_cast_marks_v1(&state, steps);
    let &[(spell, target)] = marks.as_slice() else {
        panic!("one Three Steps Ahead target row: {marks:?}");
    };
    assert!(matches!(
        state.engine.event_history.get(trigger),
        Some(CommittedEvent::Targeted { targeting_stack_item, .. })
            if *targeting_stack_item != identity
    ));
    assert_eq!(target, insect);
    let history = &state.engine.event_history;
    let copies: Vec<usize> = (trigger + 1..history.len())
        .filter(|&at| {
            matches!(history.get(at),
                Some(CommittedEvent::CreateToken { token_def, controller, .. })
                    if *token_def == insect_def && *controller == actor)
        })
        .collect();
    let &[early, late] = copies.as_slice() else {
        panic!("two new Insects: {copies:?}");
    };
    assert!(attack < trigger && trigger < spell && spell < early);
    assert!((early + 1..late).any(|at| {
        matches!(history.get(at), Some(CommittedEvent::ZoneChange {
            object, from: Zone::Stack, to: Zone::Graveyard, ..
        }) if *object == steps)
    }));
    assert_eq!(token_copies_v1(&state, actor, insect_def).len(), before + 2);
    assert_eq!(token_receipts_v1(&state).len(), 1);

    let mut wrong = Vec::new();
    let label = "Three Steps Ahead copied the Insect before the Chariot";
    let finished = reanimated_v1(&state, actor, paid);
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            ("without the spell target", &|game| {
                r9_unrelated_row_v1(game, spell)
            }),
            ("without the trigger target", &|game| {
                r9_unrelated_row_v1(game, trigger)
            }),
        ],
    );
    finished_relabeled_verdict_v1(&mut wrong, label, actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 2 (Popular route, Insect accounting): the game of
/// `flat_v9_round9_eternal_reflection_insect` with Three Steps Ahead in copy
/// mode copying the original Insect instead. The Metamorph copying the paid
/// copy holds; with Three Steps Ahead's target row replaced by an unrelated
/// row, it is refused (three outcomes for two triggers).
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9_popular_three_steps_ahead_insect() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, insects, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    let (steps, _) = r9_three_steps_copying_v1(&mut state, actor, insects[0]);
    let (_, marks) = r9_cast_marks_v1(&state, steps);
    let [(marker, _)] = marks.as_slice() else {
        panic!("one target row: {marks:?}");
    };
    let marker = *marker;
    let no_target: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, marker);
    finished_verdicts_v1(
        &mut wrong,
        "three steps insect: Three Steps Ahead copied the original Insect after the paid copy",
        &reanimated_v1(&state, actor, paid),
        &[(
            "Three Steps Ahead's target row replaced by an unrelated row",
            no_target,
        )],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// A copied Three Steps Ahead has its own creation, target and departure,
/// but no cast. Each resolution can explain only one run of new Insects.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round11_popular_chandra_copies_three_steps() {
    let actor = PlayerId::P0;
    let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let &[(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let chandra = put(
        &mut state,
        actor,
        "Chandra, Hope's Beacon",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, chandra, 5);
    let before = token_copies_v1(&state, actor, insect_def).len();
    let steps = cast_three_steps_copy_v1(&mut state, actor, insects[0]);
    // Keep the target on the copy.
    settle_choosing_v1(&mut state, None);
    let (original, marks) = r9_cast_marks_v1(&state, steps);
    let &[(first, target)] = marks.as_slice() else {
        panic!("one cast target: {marks:?}");
    };
    assert_eq!(target, insects[0]);
    let history = &state.engine.event_history;
    let (start, copy, id) = (first + 1..history.len())
        .find_map(|at| match history.get(at) {
            Some(CommittedEvent::SpellCopyCreatedV1 {
                copy,
                stack_item_id,
                origin,
            }) if origin.parent == steps => Some((at, *copy, *stack_item_id)),
            _ => None,
        })
        .expect("Chandra's spell copy");
    assert_ne!(id, original);
    assert_eq!(casts_of_v1(&state, copy, start), 0);
    let marker = (start + 1..history.len())
        .find(|&at| {
            matches!(history.get(at),
                Some(CommittedEvent::Targeted { targeting_stack_item, target, .. })
                    if *targeting_stack_item == id && *target == insects[0]
            )
        })
        .expect("the spell copy kept the target");
    let runs: Vec<_> = (marker + 1..history.len())
        .filter(|&at| {
            matches!(history.get(at),
                Some(CommittedEvent::CreateToken { token_def, controller, .. })
                    if *token_def == insect_def && *controller == actor
            )
        })
        .collect();
    let &[early, late] = runs.as_slice() else {
        panic!("two Insects: {runs:?}");
    };
    assert!((early + 1..late).any(|at| matches!(history.get(at),
        Some(CommittedEvent::SpellCopyCeasedV1 { copy: object, stack_item_id })
            if *object == copy && *stack_item_id == id
    )));
    assert!((late + 1..history.len()).any(|at| matches!(history.get(at),
        Some(CommittedEvent::ZoneChange { object, from: Zone::Stack, .. }) if *object == steps
    )));
    assert_eq!(token_copies_v1(&state, actor, insect_def).len(), before + 2);
    assert_eq!(token_receipts_v1(&state).len(), 1);
    let mut wrong = Vec::new();
    let finished = reanimated_v1(&state, actor, paid);
    let label = "Chandra's copy and Three Steps each copied an Insect";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            ("without the cast target", &|game| {
                r9_unrelated_row_v1(game, first)
            }),
            ("without the copy target", &|game| {
                r9_unrelated_row_v1(game, marker)
            }),
            ("without the copy creation", &|game| {
                r9_unrelated_row_v1(game, start)
            }),
            ("third Insect", &|game| {
                r11c_extra_insect_v1(game, actor, insect_def)
            }),
        ],
    );
    finished_relabeled_verdict_v1(&mut wrong, label, actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

#[cfg(feature = "popular-202612-fixtures")]
fn r11c_extra_insect_v1(game: &GameState, actor: PlayerId, insect: u16) -> GameState {
    let mut altered = game.clone();
    crate::event::propose_and_commit(
        &mut altered,
        crate::event::ProposedEvent::create_token(insect, actor),
    );
    altered
}

/// At priority the spells still on the stack have not made any tokens.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round11_popular_waiting_three_steps() {
    let actor = PlayerId::P0;
    let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let &[(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    reanimate_metamorph_copying_v1(&mut state, actor, paid);
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |game, decision| {
            game.active_player == actor
                && game.turn > turn
                && game.step == Step::Main1
                && idle_v1(game, decision)
        },
        |_, _| None,
    );
    let before = token_copies_v1(&state, actor, insect_def).len();
    let mut wrong = Vec::new();
    for copied in [false, true] {
        let mut game = state.clone();
        if copied {
            let chandra = put(
                &mut game,
                actor,
                "Chandra, Hope's Beacon",
                Zone::Battlefield,
            );
            crate::planeswalker_v1::add_loyalty_counters(&mut game, chandra, 5);
        }
        let steps = cast_three_steps_copy_v1(&mut game, actor, insects[0]);
        for unresolved in (1..=1 + usize::from(copied)).rev() {
            run_until_v1(
                &mut game,
                |g, d| {
                    matches!(d, Decision::CastSpellOrPass { .. })
                        && g.stack.len() == unresolved
                        && g.stack[0].source == steps
                        && g.stack[unresolved - 1].is_copy == (unresolved == 2)
                        && g.engine.pending_effect.is_none()
                        && g.engine.pending_triggers.is_empty()
                },
                |_, _| None,
            );
            assert_eq!(
                token_copies_v1(&game, actor, insect_def).len(),
                before + 1 + usize::from(copied) - unresolved
            );
            let label = format!("Three Steps copied={copied} waiting={unresolved}");
            verdict_v1(&mut wrong, &label, &game, false);
            let extra = r11c_extra_insect_v1(&game, actor, insect_def);
            verdict_v1(&mut wrong, &format!("{label} extra Insect"), &extra, true);
        }
        // The two-resolution control is in chandra_copies_three_steps.
        if !copied {
            settle_choosing_v1(&mut game, None);
            assert_eq!(token_copies_v1(&game, actor, insect_def).len(), before + 1);
            verdict_v1(&mut wrong, "Three Steps alone resolved", &game, false);
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 2 (Popular route, Reflection and an inherited grant):
/// `actor`'s Mockingbird enters as its Llanowar Elves and Reflection of
/// Kiki-Jiki copies it: a receipt-free Elves token with the grant (and
/// haste). The Metamorph copying it the same turn holds; with the
/// Reflection's `Tap` row replaced by an unrelated row, or its target row
/// naming the plain Elves, it is refused.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9_popular_reflection_grant() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let bird = r9_mockingbird_copying_v1(&mut state, actor, elves);
    let (_, token, marker, tap) = r9_reflection_copying_v1(&mut state, actor, bird);
    assert!(
        bird_granted_v1(&state, token),
        "the Reflection's copy of the Mockingbird is a Bird with flying"
    );
    let no_source: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, tap);
    let plain_target: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let link = live_link_v1(game, elves);
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["target"] = link.object.0.into();
            row["Targeted"]["target_zone_change_count"] = link.zone_change_count.into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "reflection grant: Reflection of Kiki-Jiki copied the actor's Mockingbird",
        &reanimated_v1(&state, actor, token),
        &[
            (
                "the Reflection's Tap row replaced by an unrelated row",
                no_source,
            ),
            (
                "the Reflection's target row naming the plain Elves",
                plain_target,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The opponent's main phase: it casts Fractured Identity at `target`
/// (`actor`'s token), which resolves. Returns the opponent's one new token.
#[cfg(feature = "popular-202612-fixtures")]
fn r9_opponent_exiles_v1(
    state: &mut GameState,
    actor: PlayerId,
    target: ObjectId,
) -> Result<ObjectId, String> {
    let opponent = actor.opponent();
    let definition = state.objects.get(target).card_def;
    let turn = state.turn;
    run_until_v1(
        state,
        |state, decision| {
            state.active_player == opponent
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    let before = token_copies_v1(state, opponent, definition);
    let fractured = put(state, opponent, "Fractured Identity", Zone::Hand);
    add_mana_v1(
        state,
        opponent,
        &[(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)],
    );
    cast_v1(state, fractured, &[Target::Object(target)]);
    settle_choosing_v1(state, None);
    if state.objects.get(target).zone != Zone::Exile {
        return Err("setup: the second Fractured Identity did not exile its target".into());
    }
    Ok(r9_new_copy_v1(&before, state, opponent, definition))
}

/// Round 9, finding 3: round 8's inherited-grant label 5 (`actor`'s Esika's
/// Chariot copied the granted Fractured Identity Elves token). Before any
/// named copy observes the Chariot output, the opponent's Fractured
/// Identity exiles it and the opponent creates a new Elves token, a Bird
/// with flying. The opponent's Metamorph copying that token holds, also
/// under B21; with the Chariot trigger's target row, or the Mockingbird's
/// entry application, replaced by an unrelated row, it is refused. The
/// plain chain (Fractured Identity on the plain Elves, the Chariot's copy,
/// the opponent's Fractured Identity) holds.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9_popular_fractured_identity_intermediate() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let (board, [elves, bird, fractured]) = mockingbird_elves_v1(actor);
    let applied = r9_row_v1(&board, 0, |row| {
        row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["host"]["object"].as_u64()
            == Some(u64::from(bird.0))
    });
    // The chain: Fractured Identity on `first`, the Chariot's copy of that
    // token, then the opponent's Fractured Identity on the Chariot's copy.
    let chain = |first: ObjectId| {
        let mut game = board.clone();
        let token = fractured_identity_token_v1(&mut game, actor, fractured, first, None);
        let chariot = chariot_attack_copying_v1(&mut game, actor, token);
        let definition = game.objects.get(token).card_def;
        let copy = token_copies_v1(&game, actor, definition)
            .into_iter()
            .find(|&copy| copy != token)
            .expect("the Chariot's copy");
        let attack = r9_row_v1(&game, 0, |row| {
            row["DeclaredAttacker"]["source"].as_u64() == Some(u64::from(chariot.0))
        });
        let marker = targeted_after_v1(&game, attack, token);
        let made = continued_v1(&game, |game| {
            r9_opponent_exiles_v1(game, actor, copy).map(|_| ())
        });
        let last = made.as_ref().ok().map(|game| {
            *token_copies_v1(game, opponent, definition)
                .last()
                .expect("the opponent's token")
        });
        (made, last, marker)
    };
    let (granted, last, marker) = chain(bird);
    if let (Ok(game), Some(last)) = (&granted, last) {
        assert!(
            bird_granted_v1(game, last),
            "the opponent's new token is a Bird with flying"
        );
    }
    let finished = match (granted, last) {
        (Ok(game), Some(last)) => reanimated_v1(&game, opponent, last),
        (Err(reason), _) => Err(reason),
        (Ok(_), None) => Err("setup: no opponent token".into()),
    };
    let no_target: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, marker);
    let no_origin: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, applied);
    let label = "intermediate: the opponent's Fractured Identity exiled the Chariot's granted copy";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            (
                "the Chariot trigger's target row replaced by an unrelated row",
                no_target,
            ),
            (
                "the Mockingbird's entry application replaced by an unrelated row",
                no_origin,
            ),
        ],
    );
    finished_relabeled_verdict_v1(&mut wrong, label, opponent, &finished);
    let (plain, last, _) = chain(elves);
    let plain_finished = match (plain, last) {
        (Ok(game), Some(last)) => reanimated_v1(&game, opponent, last),
        (Err(reason), _) => Err(reason),
        (Ok(_), None) => Err("setup: no opponent token".into()),
    };
    finished_verdicts_v1(
        &mut wrong,
        "intermediate: the plain chain",
        &plain_finished,
        &[],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 4: a Servo from Saheeli, Sublime Artificer's
/// noncreature-spell trigger; `actor`'s Mockingbird enters as a copy of it
/// (a Bird-granted Servo); Saheeli's -2 makes the original Servo a copy of
/// the Mockingbird until end of turn, and Phantasmal Image enters copying
/// the original Servo during that effect (its entry application records the
/// grant). After cleanup the Servo is ordinary again.
/// - Servo 1: the Metamorph copying the ordinary Servo holds.
/// - Servo 2 to 4: Lightning Bolt then kills the Servo. The Image's
///   observation lies under Saheeli's effect and the Metamorph's after it,
///   so they may disagree: holds (2). The Image's entry application without
///   the grant contradicts the effect it was taken under: refused (3). Under
///   B21 it holds (4).
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9_popular_servo_temporary_copy() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let mut state = ready_v1(actor);
    let saheeli = put(
        &mut state,
        actor,
        "Saheeli, Sublime Artificer",
        Zone::Battlefield,
    );
    // Rulings 1181-1191: her five starting loyalty counters, as the earlier
    // Saheeli fixtures give her, so the real -2 can be activated.
    crate::planeswalker_v1::add_loyalty_counters(&mut state, saheeli, 5);
    let servo = servo_from_cast_v1(&mut state, actor);
    let bird = r9_mockingbird_copying_v1(&mut state, actor, servo);
    saheeli_copy_v1(&mut state, saheeli, servo, bird);
    assert!(
        bird_granted_v1(&state, servo),
        "the original Servo is a copy of the Bird-granted Servo"
    );
    let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    cast_v1(&mut state, image, &[]);
    entry_choosing_v1(&mut state, image, servo, idle_v1);
    assert!(
        bird_granted_v1(&state, image),
        "the Image copied the Servo under Saheeli's effect, with the grant"
    );
    let image_entry =
        entry_application_row_v1(&state, image, state.objects.get(image).zone_change_count);
    let turn = state.turn;
    run_until_v1(
        &mut state,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    assert!(
        !bird_granted_v1(&state, servo),
        "after cleanup the Servo is ordinary again"
    );
    let copied = reanimated_v1(&state, actor, servo);
    finished_verdicts_v1(
        &mut wrong,
        "servo 1: the Metamorph copying the ordinary Servo",
        &copied,
        &[],
    );
    let departed = copied.and_then(|game| {
        // The Metamorph that copied the Servo (its retained copy record).
        let metamorph = game.engine.event_history.iter().find_map(|event| match event {
            CommittedEvent::MeddlingMageEntryV1 { journal } => match journal.as_ref() {
                crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1::MetamorphCopied {
                    entrant,
                    copy,
                    ..
                } if copy.copied.source == servo => Some(entrant.source),
                _ => None,
            },
            _ => None,
        });
        // Rulings 1063-1068: this continuation's own Bolt sequence, read at
        // the first return after the Servo leaves, before idle is assumed or
        // a panic classified (as round 8's label 25). A retained refusal
        // there is the verdict's reason.
        let departure = |game: &GameState, after: &str| -> Result<(), String> {
            let retained =
                crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained(game);
            let abilities = crate::event::validate_copied_token_abilities_v1(game);
            let checkpoint = crate::linked_aura_operation_v1::entry_checkpoint_in_flight_v1(game);
            println!(
                "servo 2: the Servo left at the return of {after}: zone {:?}, retained check                  {retained:?}, copied token abilities {abilities:?}, entry checkpoint in flight                  {checkpoint}",
                game.objects.get(servo).zone
            );
            retained.map_err(|error| {
                format!("the retained check refused the Servo's departure: {error}")
            })
        };
        continued_v1(&game, |game| {
            let Some(metamorph) = metamorph else {
                return Err("setup: no retained Metamorph copy of the Servo".into());
            };
            let bolt = put(game, actor, "Lightning Bolt", Zone::Hand);
            add_mana_v1(game, actor, &[(ManaColor::R, 1)]);
            cast_v1(game, bolt, &[Target::Object(servo)]);
            let mut departed = false;
            for _ in 0..400 {
                let decision = engine::advance_until_decision(game);
                if game.objects.get(servo).zone != Zone::Battlefield {
                    departure(game, "an advance")?;
                    departed = true;
                    break;
                }
                if matches!(decision, Decision::Halted { .. }) {
                    return Err(format!("setup: halted before the Servo left: {decision:?}"));
                }
                if let Err(error) = engine::step(game, first_answer_v1(&decision)) {
                    return Err(format!("setup: {error}"));
                }
                if game.objects.get(servo).zone != Zone::Battlefield {
                    departure(game, "a step")?;
                    departed = true;
                    break;
                }
            }
            if !departed {
                return Err("setup: the Servo never left".into());
            }
            settle_choosing_v1(game, None);
            if game.objects.get(servo).zone == Zone::Battlefield
                || game.objects.get(image).zone != Zone::Battlefield
                || game.objects.get(metamorph).zone != Zone::Battlefield
            {
                return Err("setup: the Servo did not leave, or the Image or Metamorph left".into());
            }
            Ok(())
        })
    });
    let ungranted: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, image_entry, |row| {
            if let Some(mods) = row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]
                ["values"]["mods"]
                .as_object_mut()
            {
                mods.remove("creature_grant_v1");
            }
        })
    };
    let label = "servo 2: Lightning Bolt killed the Servo after the Metamorph copied it";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &departed,
        &[(
            "servo 3: the Image's entry application under Saheeli's effect without the grant",
            ungranted,
        )],
    );
    finished_relabeled_verdict_v1(&mut wrong, "servo 4: under B21", actor, &departed);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1181-1191: `actor`'s one Esika's Chariot `chariot`, crewed by
/// its two Cats `cats` (the same three objects every turn), attacks at this
/// main phase and its trigger copies `target`. Every search starts at the
/// history before the crew activation (`r9_row_v1` finds the first match):
/// this Chariot's new attack, then its trigger's target row naming `target`
/// after the attack, then the new token's creation after that row. Returns
/// the attack, the target row, the creation and the new token.
#[cfg(feature = "popular-202612-fixtures")]
fn r9_chariot_reused_attack_v1(
    state: &mut GameState,
    actor: PlayerId,
    chariot: ObjectId,
    cats: [ObjectId; 2],
    target: ObjectId,
) -> (usize, usize, usize, ObjectId) {
    let definition = state.objects.get(target).card_def;
    let before = token_copies_v1(state, actor, definition);
    let boundary = state.engine.event_history.len();
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
    act_v1(state, Action::ActivateAbility(chariot, 0));
    for cat in cats {
        match next_v1(state) {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(cat)) =>
            {
                act_v1(state, Action::ChooseEffectTarget(Target::Object(cat)));
            }
            other => panic!("expected the crew choice of {cat:?}, got {other:?}"),
        }
    }
    match next_v1(state) {
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => act_v1(state, Action::FinishEffectSelection),
        other => panic!("expected the crew to be complete, got {other:?}"),
    }
    settle_choosing_v1(state, None);
    run_until_v1(
        state,
        |_, decision| matches!(decision, Decision::DeclareAttackers { .. }),
        |_, _| None,
    );
    act_v1(state, Action::DeclareAttackers(vec![chariot]));
    let targeted = std::cell::Cell::new(false);
    run_until_v1(
        state,
        |state, decision| state.step == Step::Main2 && idle_v1(state, decision),
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(target)) =>
            {
                targeted.set(true);
                Some(Action::ChooseTarget(Target::Object(target)))
            }
            _ => None,
        },
    );
    assert!(targeted.get(), "the Chariot's trigger targeted {target:?}");
    let token = r9_new_copy_v1(&before, state, actor, definition);
    let attack = r9_row_v1(state, boundary, |row| {
        row["DeclaredAttacker"]["source"].as_u64() == Some(u64::from(chariot.0))
    });
    let marker = targeted_after_v1(state, attack, target);
    let created = r9_row_v1(state, marker, |row| {
        row["CreateToken"]["object"].as_u64() == Some(u64::from(token.0))
    });
    assert!(
        boundary < attack && attack < marker && marker < created,
        "this attack's rows in order: boundary {boundary}, attack {attack}, target row {marker}, \
         creation {created}"
    );
    (attack, marker, created, token)
}

/// Round 9, finding 5, as corrected by rulings 1181-1191: from the granted
/// Fractured Identity Elves token, `actor`'s one Esika's Chariot, crewed by
/// the same two Cats, attacks on seven successive turns (normal untaps in
/// between), each time copying the latest granted token (the opponent's
/// life raised first so the game lasts). Each attack's rows are found from
/// the history before its crew activation, in increasing positions, and the
/// seven outputs are distinct Birds with flying (turn and row evidence
/// printed). The Metamorph copying the fifth output holds (the prior
/// shorter positive), and so does the one copying the seventh, also under
/// B21: the ancestry is read from strictly earlier evidence, with no fixed
/// depth. With the third attack's target row replaced by an unrelated row
/// (a broken earlier link), the Metamorph copying the seventh is refused.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9_popular_chariot_generations() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (board, [_, bird, fractured]) = mockingbird_elves_v1(actor);
    let mut state = board.clone();
    state.players[actor.opponent().index()].life = 100;
    for seat in [actor, actor.opponent()] {
        for _ in 0..8 {
            put(&mut state, seat, "Forest", Zone::Library);
        }
    }
    let mut latest = fractured_identity_token_v1(&mut state, actor, fractured, bird, None);
    let chariot = put(&mut state, actor, "Esika's Chariot", Zone::Battlefield);
    let cats = [
        put(&mut state, actor, "Green Cat Token", Zone::Battlefield),
        put(&mut state, actor, "Green Cat Token", Zone::Battlefield),
    ];
    for cat in cats {
        state.objects.get_mut(cat).v4.is_token = true;
    }
    let mut markers = Vec::new();
    let mut outputs: Vec<ObjectId> = Vec::new();
    let mut previous = 0;
    let mut fifth = None;
    for generation in 1..=7 {
        if generation > 1 {
            let turn = state.turn;
            run_until_v1(
                &mut state,
                |state, decision| {
                    state.active_player == actor
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
        }
        let (attack, marker, created, token) =
            r9_chariot_reused_attack_v1(&mut state, actor, chariot, cats, latest);
        println!(
            "generations: {generation} on turn {}: attack at {attack}, target row at {marker} \
             naming {latest:?}, creation at {created} of {token:?}",
            state.turn
        );
        assert!(
            previous < attack && !outputs.contains(&token) && bird_granted_v1(&state, token),
            "generation {generation}: a new attack after the previous creation, a new output, a \
             Bird with flying"
        );
        previous = created;
        markers.push(marker);
        outputs.push(token);
        latest = token;
        if generation == 5 {
            fifth = Some((state.clone(), latest));
        }
    }
    let (fifth_game, fifth_token) = fifth.expect("the fifth generation");
    finished_verdicts_v1(
        &mut wrong,
        "generations: the Metamorph copying the fifth Chariot output",
        &reanimated_v1(&fifth_game, actor, fifth_token),
        &[],
    );
    let third = markers[2];
    let broken: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, third);
    let finished = reanimated_v1(&state, actor, latest);
    let label = "generations: the Metamorph copying the seventh Chariot output";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[(
            "the third attack's target row replaced by an unrelated row",
            broken,
        )],
    );
    finished_relabeled_verdict_v1(&mut wrong, label, actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9, finding 9: Fractured Identity's original target row, bound to
/// its publication. Direct (at the Mockingbird), redirected by `actor`'s
/// Misdirection (from the plain Elves to the Mockingbird), and redirected
/// by the opponent's Misdirection (from the plain Elves to the Mockingbird,
/// the redirect row the opponent's). Each genuine game holds; with only the
/// original target row's `targeting_controller` set to the opponent, each is
/// refused.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9_popular_fractured_identity_marker() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let elves_def = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let (board, [elves, bird, fractured]) = mockingbird_elves_v1(actor);
    let mut direct = board.clone();
    let direct_token = fractured_identity_token_v1(&mut direct, actor, fractured, bird, None);
    let mut redirected = board.clone();
    let redirected_token =
        fractured_identity_token_v1(&mut redirected, actor, fractured, elves, Some(bird));
    let mut opposing = board.clone();
    let before = token_copies_v1(&opposing, actor, elves_def);
    add_mana_v1(
        &mut opposing,
        actor,
        &[(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)],
    );
    cast_v1(&mut opposing, fractured, &[Target::Object(elves)]);
    let misdirection = put(&mut opposing, opponent, "Misdirection", Zone::Hand);
    add_mana_v1(
        &mut opposing,
        opponent,
        &[(ManaColor::U, 2), (ManaColor::C, 3)],
    );
    run_until_v1(
        &mut opposing,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player, castable_spells, .. }
                if *player == opponent && castable_spells.contains(&misdirection))
                && state
                    .stack
                    .last()
                    .is_some_and(|item| item.source == fractured)
        },
        |_, _| None,
    );
    act_v1(&mut opposing, Action::CastSpell(misdirection));
    let retargeted = std::cell::Cell::new(false);
    run_until_v1(&mut opposing, idle_v1, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => {
            Some(Action::ChooseCastMode(crate::engine::CastMode::Normal))
        }
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(fractured)) =>
        {
            Some(Action::ChooseTarget(Target::Object(fractured)))
        }
        Decision::ChooseEffectTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(bird)) =>
        {
            retargeted.set(true);
            Some(Action::ChooseEffectTarget(Target::Object(bird)))
        }
        _ => None,
    });
    assert!(
        retargeted.get() && opposing.objects.get(bird).zone == Zone::Exile,
        "the opponent's Misdirection redirected Fractured Identity to its Mockingbird"
    );
    let opposing_token = r9_new_copy_v1(&before, &opposing, actor, elves_def);
    for (label, game, token, redirect_controller) in [
        ("marker: direct", &direct, direct_token, None),
        (
            "marker: redirected by the actor's Misdirection",
            &redirected,
            redirected_token,
            Some(actor),
        ),
        (
            "marker: redirected by the opponent's Misdirection",
            &opposing,
            opposing_token,
            Some(opponent),
        ),
    ] {
        let (_, marks) = r9_cast_marks_v1(game, fractured);
        let original = marks.first().expect("the original target row").0;
        if let Some(controller) = redirect_controller {
            let last = marks.last().expect("the redirect row").0;
            let recorded = match game.engine.event_history.get(last) {
                Some(CommittedEvent::Targeted {
                    targeting_controller,
                    ..
                }) => *targeting_controller,
                other => panic!("the redirect row: {other:?}"),
            };
            println!(
                "{label}: target rows {marks:?}, the redirect row's controller {recorded:?} \
                 (the redirecting player {controller:?})"
            );
            assert!(
                original < last,
                "{label}: the original row, then the redirect row"
            );
        }
        let contradicted: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
            with_history_row_v1(game, original, |row| {
                row["Targeted"]["targeting_controller"] = serde_json::json!(opponent.index());
            })
        };
        finished_verdicts_v1(
            &mut wrong,
            label,
            &reanimated_v1(game, actor, token),
            &[(
                "the original target row's targeting controller the opponent",
                contradicted,
            )],
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9b of PR #1173 (rulings 1029-1038), item 1: the Reflection Insect
/// game of `flat_v9_round9_eternal_reflection_insect`, with Giver of Runes
/// first activated in the same main phase at an unrelated Llanowar Elves and
/// resolved; then Reflection of Kiki-Jiki copies the original Insect. The
/// order is asserted: Giver's target row, then the Reflection's tap, then its
/// target row. The Metamorph copying the paid copy holds, also under B21;
/// with the Reflection's target row under Giver's identity (a reused
/// identity), or with the Reflection's tap moved after its target row (a
/// later tap for an earlier marker), it is refused.
#[test]
fn flat_v9_round9b_eternal_reflection_after_giver() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, insects, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    let giver = put(&mut state, actor, "Giver of Runes", Zone::Battlefield);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let from = state.engine.event_history.len();
    giver_protection_v1(&mut state, giver, elves, GIVER_COLORLESS_V1);
    settle_choosing_v1(&mut state, None);
    let giver_marker = r9_row_v1(&state, from, |row| {
        row["Targeted"]["target"].as_u64() == Some(u64::from(elves.0))
    });
    let giver_identity = match state.engine.event_history.get(giver_marker) {
        Some(CommittedEvent::Targeted {
            targeting_stack_item,
            ..
        }) => *targeting_stack_item,
        other => panic!("Giver's target row: {other:?}"),
    };
    let (_, _, marker, tap) = r9_reflection_copying_v1(&mut state, actor, insects[0]);
    assert!(
        giver_marker < tap && tap < marker,
        "Giver's target row {giver_marker}, the Reflection's tap {tap}, its target row {marker}"
    );
    let reused: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["targeting_stack_item"] = giver_identity.0.into();
        })
    };
    let later_tap: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| with_history_row_moved_v1(game, tap, marker);
    let finished = reanimated_v1(&state, actor, paid);
    let label = "reflection after giver: Giver of Runes resolved, then Reflection copied the \
                 original Insect";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            ("the Reflection's target row under Giver's identity", reused),
            ("the Reflection's tap moved after its target row", later_tap),
        ],
    );
    finished_b21_verdict_v1(&mut wrong, label, actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Lightning Bolt from `actor` at `target`, resolved; `target` must have
/// left the battlefield.
#[cfg(feature = "popular-202612-fixtures")]
fn r9b_bolted_v1(state: &mut GameState, actor: PlayerId, target: ObjectId) -> Result<(), String> {
    let bolt = put(state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::R, 1)]);
    cast_v1(state, bolt, &[Target::Object(target)]);
    settle_choosing_v1(state, None);
    if state.objects.get(target).zone == Zone::Battlefield {
        return Err("setup: the Bolt's target survived".into());
    }
    Ok(())
}

/// Round 9b, item 2 (Three Steps Ahead): the game of
/// `flat_v9_round9_popular_three_steps_ahead_grant`, then Lightning Bolt
/// kills the Mockingbird (whose printing is Mockingbird; its entry
/// application says Llanowar Elves at the copy) before the Metamorph takes
/// the token. It holds; with Three Steps Ahead's target row replaced by an
/// unrelated row (a broken earlier link), or its original target row's
/// targeting controller the opponent, it is refused.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9b_popular_three_steps_departed_model() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let bird = r9_mockingbird_copying_v1(&mut state, actor, elves);
    let (steps, token) = r9_three_steps_copying_v1(&mut state, actor, bird);
    let (_, marks) = r9_cast_marks_v1(&state, steps);
    let [(marker, _)] = marks.as_slice() else {
        panic!("one target row: {marks:?}");
    };
    let marker = *marker;
    let departed = continued_v1(&state, |game| r9b_bolted_v1(game, actor, bird));
    let no_target: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, marker);
    let other_controller: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["targeting_controller"] = serde_json::json!(actor.opponent().index());
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "three steps departed: Three Steps Ahead copied the Mockingbird, which then died",
        &departed.and_then(|game| reanimated_v1(&game, actor, token)),
        &[
            (
                "Three Steps Ahead's target row replaced by an unrelated row",
                no_target,
            ),
            (
                "Three Steps Ahead's original target row by the opponent",
                other_controller,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9b, item 2 (Reflection): the game of
/// `flat_v9_round9_popular_reflection_grant`, then Lightning Bolt kills the
/// Mockingbird before the Metamorph takes the Reflection's token. It holds;
/// with the Reflection's target row replaced by an unrelated row, it is
/// refused.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9b_popular_reflection_departed_model() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let bird = r9_mockingbird_copying_v1(&mut state, actor, elves);
    let (_, token, marker, _) = r9_reflection_copying_v1(&mut state, actor, bird);
    let departed = continued_v1(&state, |game| r9b_bolted_v1(game, actor, bird));
    let no_target: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, marker);
    finished_verdicts_v1(
        &mut wrong,
        "reflection departed: Reflection copied the Mockingbird, which then died",
        &departed.and_then(|game| reanimated_v1(&game, actor, token)),
        &[(
            "the Reflection's target row replaced by an unrelated row",
            no_target,
        )],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// `actor` casts Blue Sun's Twilight ({X}{U}{U}) with {U}{U} and five more
/// mana at `target`, announcing X exactly five against the issued options
/// (which start at the target's mana value, as `cast_twilight` in
/// `tests/standard/standard_magezero_family_ef_v1.rs` reads them), and it
/// resolves: at X five or more it makes a receipt-free token copy. Returns
/// the spell, the copy and the target row's position.
fn r9b_blue_sun_copying_v1(
    state: &mut GameState,
    actor: PlayerId,
    target: ObjectId,
) -> (ObjectId, ObjectId, usize) {
    let definition = state.objects.get(target).card_def;
    let before = token_copies_v1(state, actor, definition);
    let spell = put(state, actor, "Blue Sun's Twilight", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::U, 2), (ManaColor::C, 5)]);
    let from = state.engine.event_history.len();
    assert!(
        matches!(next_v1(state), Decision::CastSpellOrPass { castable_spells, .. }
            if castable_spells.contains(&spell)),
        "Blue Sun's Twilight is castable"
    );
    act_v1(state, Action::CastSpell(spell));
    let targeted = std::cell::Cell::new(false);
    let announced_five = std::cell::Cell::new(false);
    run_until_v1(state, idle_v1, |state, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(target)) =>
        {
            targeted.set(true);
            Some(Action::ChooseTarget(Target::Object(target)))
        }
        Decision::ChooseEffectOption { option_count, .. }
            if state
                .engine
                .pending_cast
                .as_ref()
                .is_some_and(|pending| pending.spell == spell) =>
        {
            let minimum = crate::card_def::CARD_DEFS
                [usize::from(state.objects.get(target).card_def)]
            .mana_value;
            let option = 5u16
                .checked_sub(minimum)
                .expect("the target's mana value is at most five");
            assert!(
                option < *option_count,
                "X five is offered: options from {minimum}, {option_count} of them"
            );
            announced_five.set(true);
            Some(Action::ChooseEffectOption(option))
        }
        _ => None,
    });
    assert!(
        targeted.get() && announced_five.get(),
        "Blue Sun's Twilight targeted {target:?} and announced X five"
    );
    let token = r9_new_copy_v1(&before, state, actor, definition);
    let marker = r9_row_v1(state, from, |row| {
        row["Targeted"]["target"].as_u64() == Some(u64::from(target.0))
    });
    assert!(
        token_receipts_v1(state)
            .iter()
            .all(|&(_, named, _)| named != token),
        "no receipt names Blue Sun's Twilight's copy"
    );
    (spell, token, marker)
}

/// Round 9b, item 3 (Popular): `actor`'s Mockingbird enters as its Llanowar
/// Elves and Blue Sun's Twilight at X five copies it: a receipt-free Elves
/// token with the grant. The Metamorph taking it holds; with Blue Sun's
/// Twilight's target row replaced by an unrelated row, or naming the plain
/// Elves, it is refused.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round9b_popular_blue_suns_twilight_grant() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let bird = r9_mockingbird_copying_v1(&mut state, actor, elves);
    let (_, token, marker) = r9b_blue_sun_copying_v1(&mut state, actor, bird);
    assert!(
        bird_granted_v1(&state, token),
        "Blue Sun's Twilight's copy of the Mockingbird is a Bird with flying"
    );
    let no_target: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, marker);
    let plain_target: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let link = live_link_v1(game, elves);
        with_history_row_v1(game, marker, |row| {
            row["Targeted"]["target"] = link.object.0.into();
            row["Targeted"]["target_zone_change_count"] = link.zone_change_count.into();
        })
    };
    finished_verdicts_v1(
        &mut wrong,
        "blue sun grant: Blue Sun's Twilight at X five copied the actor's Mockingbird",
        &reanimated_v1(&state, actor, token),
        &[
            (
                "Blue Sun's Twilight's target row replaced by an unrelated row",
                no_target,
            ),
            (
                "Blue Sun's Twilight's target row naming the plain Elves",
                plain_target,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9b, item 3 (Eternal): the Insect game, then Blue Sun's Twilight at
/// X five copies the original fallback Insect (a separate creation run).
/// The Metamorph copying the paid copy holds; with Blue Sun's Twilight's
/// target row replaced by an unrelated row, it is refused.
#[test]
fn flat_v9_round9b_eternal_blue_suns_twilight_insect() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, insects, insect_def) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, paid, _)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let paid = *paid;
    let (_, copy, marker) = r9b_blue_sun_copying_v1(&mut state, actor, insects[0]);
    assert_eq!(state.objects.get(copy).card_def, insect_def);
    let no_target: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r9_unrelated_row_v1(game, marker);
    finished_verdicts_v1(
        &mut wrong,
        "blue sun insect: Blue Sun's Twilight at X five copied the original Insect",
        &reanimated_v1(&state, actor, paid),
        &[(
            "Blue Sun's Twilight's target row replaced by an unrelated row",
            no_target,
        )],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 9b, item 4, as corrected by rulings 1134-1145: `actor` bestows
/// Springheart Nantuko on Llanowar Elves, animates Creeping Tar Pit and
/// casts Animate Dead at the opponent's Phantasmal Image in its graveyard.
/// The Aura enters, its trigger (published as a copy producer, its evidence
/// that entry) returns the Image under `actor`'s control, and the Image
/// enters as a copy of Tar Pit: a land, not a creature (the animation is no
/// copiable value), so `actor`'s landfall trigger waits on the stack. At
/// that first checkpoint the positions, states, stack and pending triggers
/// are printed, and the borrowed Image, land and noncreature, the publication
/// bound to the Aura and its entry, and the Image's entry after it are
/// asserted. Then play settles to idle, in whatever order the triggers
/// resolve: Animate Dead, enchanting no creature, goes to the graveyard and
/// its leave trigger sacrifices the Image (`AnimateDeadLeavesV1`), and
/// `actor` pays for the copy of the Elves. Asserted at idle: the Aura's move
/// to the graveyard, the Image's `Sacrificed` row by `actor` and its move to
/// the graveyard after it, the same Image now its owner's, one generation
/// later and its printing again, and the one paid Elves token on the
/// battlefield. Returns the game and the paid copy.
fn r9b_animated_image_v1(actor: PlayerId) -> (GameState, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Graveyard);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let elves_def = state.objects.get(elves).card_def;
    let tar_pit_def = state.objects.get(tar_pit).card_def;
    let image_def = state.objects.get(image).card_def;
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(elves));
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
    );
    activate_v1(&mut state, tar_pit, 0, &[]);
    settle_choosing_v1(&mut state, None);
    let animate = put(&mut state, actor, "Animate Dead", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    let from = state.engine.event_history.len();
    cast_v1(&mut state, animate, &[Target::Object(image)]);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    entry_choosing_v1(&mut state, image, tar_pit, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.iter().any(|item| item.source == nantuko)
    });

    // The first checkpoint: priority with the landfall trigger waiting.
    let aura_entry = r9_row_v1(&state, from, |row| {
        row["ZoneChange"]["object"].as_u64() == Some(u64::from(animate.0))
            && row["ZoneChange"]["from"] == "Stack"
            && row["ZoneChange"]["to"] == "Battlefield"
    });
    let publication = r9_row_v1(&state, aura_entry, |row| {
        row["CopyProducerAbilityPublishedV1"]["publication"]["source"]["source"].as_u64()
            == Some(u64::from(animate.0))
    });
    let image_entry = r9_row_v1(&state, publication, |row| {
        row["ZoneChange"]["object"].as_u64() == Some(u64::from(image.0))
            && row["ZoneChange"]["to"] == "Battlefield"
    });
    let evidence = match state.engine.event_history.get(publication) {
        Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication }) => {
            (publication.evidence_at, publication.source.controller)
        }
        other => panic!("Animate Dead's publication: {other:?}"),
    };
    let live = state.objects.get(image);
    let (aura_zone, entered_at) = (state.objects.get(animate).zone, live.zone_change_count);
    let land = engine::object_has_type(&state, image, crate::card_def::CardType::Land);
    let creature = engine::object_has_type(&state, image, crate::card_def::CardType::Creature);
    let stack: Vec<String> = state
        .stack
        .iter()
        .map(|item| format!("{:?} of {}", item.kind, state.objects.get(item.source).name))
        .collect();
    println!(
        "animate dead checkpoint: the Aura's entry at {aura_entry}, its trigger published at \
         {publication} (evidence at {}, controller {:?}), the Image's entry at {image_entry}; the \
         Aura {aura_zone:?}; the Image {:?} at {entered_at} as {:?}, controller {:?}, owner {:?}, \
         land {land}, creature {creature}; stack {stack:?}; pending triggers {}",
        evidence.0,
        evidence.1,
        live.zone,
        live.name,
        live.controller,
        live.owner,
        state.engine.pending_triggers.len()
    );
    assert!(
        live.zone == Zone::Battlefield
            && live.card_def == tar_pit_def
            && live.controller == actor
            && live.owner == opponent
            && land
            && !creature
            && evidence == (aura_entry, actor)
            && aura_entry < publication
            && publication < image_entry
            && matches!(
                state.engine.event_history.get(image_entry),
                Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
                    if *controller_before == opponent
            ),
        "Animate Dead's trigger, published with the Aura's entry as its evidence, returned the \
         opponent's Image under the actor's control as a copy of Tar Pit, a land and no creature, \
         the landfall trigger waiting"
    );

    // Idle: the natural sacrifice and the payment, in either order.
    settle_choosing_v1(&mut state, None);
    let history = &state.engine.event_history;
    let row_of = |test: &dyn Fn(&CommittedEvent) -> bool| {
        (image_entry..history.len()).find(|&at| history.get(at).is_some_and(test))
    };
    let aura_left = row_of(&|event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Graveyard, .. }
            if *object == animate)
    });
    let sacrificed = row_of(&|event| {
        matches!(event, CommittedEvent::Sacrificed { object, controller_before, .. }
            if *object == image && *controller_before == actor)
    });
    let image_left = row_of(&|event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Graveyard, .. }
            if *object == image)
    });
    let receipts = token_receipts_v1(&state);
    let live = state.objects.get(image);
    println!(
        "animate dead at idle: the Aura left at {aura_left:?}, the Image sacrificed at \
         {sacrificed:?} and moved to the graveyard at {image_left:?}; the Image {:?} at {} as \
         {:?}, controller {:?}, owner {:?}; receipts {receipts:?}",
        live.zone, live.zone_change_count, live.name, live.controller, live.owner
    );
    let [(_, paid, create_at)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    assert!(
        matches!((aura_left, sacrificed, image_left), (Some(a), Some(s), Some(z)) if a < s && s < z)
            && live.zone == Zone::Graveyard
            && live.owner == opponent
            && live.controller == opponent
            && live.zone_change_count == entered_at + 1
            && live.card_def == image_def
            && *create_at > image_entry
            && state.objects.get(*paid).zone == Zone::Battlefield
            && state.objects.get(*paid).card_def == elves_def,
        "the Aura left, then Animate Dead's leave trigger sacrificed the Image by the actor and \
         it went to its owner's graveyard one generation later as Phantasmal Image; the paid \
         Elves copy remains"
    );
    (state, *paid)
}

/// Round 9b, item 4, as corrected by rulings 1134-1145: the borrowed Image
/// returned by Animate Dead (`r9b_animated_image_v1`), which has already
/// been sacrificed naturally when play settles; its entry was `actor`'s
/// landfall all the same. Animate Dead 1: the Metamorph copying the paid copy
/// right away holds. Animate dead 2: from that same game, the opponent plays
/// a Forest on its turn and the Metamorph copies the paid copy on `actor`'s
/// next turn: it holds (the trigger's controller, evidenced by the Aura's
/// targeted cast, its entry and its trigger's publication). Animate dead 3:
/// an unexplained Green Insect token for `actor` after it is refused (the
/// opponent's own land entry funds nothing). Animate dead 4: the second
/// game under B21 holds.
#[test]
fn flat_v9_round9b_eternal_animate_dead_landfall() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (settled, paid) = r9b_animated_image_v1(actor);
    finished_verdicts_v1(
        &mut wrong,
        "animate dead 1: the Image sacrificed naturally, the Metamorph copying the paid copy",
        &reanimated_v1(&settled, actor, paid),
        &[],
    );
    let next_turn = continued_v1(&settled, |game| {
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == opponent
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        let forest = put(game, opponent, "Forest", Zone::Hand);
        act_v1(game, Action::PlayLand(forest));
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        Ok(())
    });
    let finished = next_turn.and_then(|game| reanimated_v1(&game, actor, paid));
    let unexplained: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let label =
        "animate dead 2: the opponent played a Forest, the Metamorph copying the paid copy \
                 on the actor's next turn";
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[(
            "animate dead 3: an unexplained Green Insect token for the actor after the \
             opponent's own land entry",
            unexplained,
        )],
    );
    finished_b21_verdict_v1(&mut wrong, "animate dead 4: under B21", actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1229-1241: the two graveyard returns of the opponent's Phantasmal
/// Image under the actor's control, by Reanimate (`r9_borrowed_image_v1`)
/// and by Animate Dead's trigger (`r9b_animated_image_v1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R9eReturnV1 {
    Reanimate,
    AnimateDead,
}

/// Rulings 1229-1241: the variant name of the history row at `at`.
fn r9e_row_name_v1(game: &GameState, at: usize) -> String {
    match serde_json::to_value(game.engine.event_history.get(at).unwrap()) {
        Ok(serde_json::Value::Object(map)) => map.keys().next().cloned().unwrap_or_default(),
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

/// Rulings 1229-1241: whether `event` could stand for another return, cast
/// or resolution between a return's evidence and the entry it explains: a
/// move onto the battlefield or off the stack, a published or bare cast, or
/// a copy-producer publication.
fn r9e_interferes_v1(event: Option<&CommittedEvent>) -> bool {
    matches!(
        event,
        Some(
            CommittedEvent::ZoneChange {
                to: Zone::Battlefield,
                ..
            } | CommittedEvent::ZoneChange {
                from: Zone::Stack,
                ..
            } | CommittedEvent::PublishedCastIdentityV1 { .. }
                | CommittedEvent::SpellCast { .. }
                | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
        )
    )
}

/// Rulings 1229-1241: the positions in `range` of `object`'s moves.
fn r9e_moves_v1(game: &GameState, object: ObjectId, range: std::ops::Range<usize>) -> Vec<usize> {
    range
        .filter(|&at| {
            matches!(
                game.engine.event_history.get(at),
                Some(CommittedEvent::ZoneChange { object: moved, .. }) if *moved == object
            )
        })
        .collect()
}

/// Rulings 1229-1241: the facts of `image`'s graveyard return by `route` in
/// `game` (its one battlefield entry, the Image departed since), read from
/// the actual history: the position of the return's evidence row
/// (Reanimate's life loss, Animate Dead's trigger publication) and a
/// summary, or the first fact that differs.
/// - The entry, from the opponent's graveyard with its `controller_before`
///   the opponent. No `Targeted` row before it names the Image or has the
///   returning spell's identity: an ordinary graveyard target writes none
///   (`engine.rs`: only battlefield targets and Zul Ashur's graveyard ones).
/// - Reanimate: one published cast by `actor`, no move of the spell from
///   the cast to the entry (it is on the stack there), the spell's own next
///   move from the stack to the graveyard, and between the entry and that
///   move `actor`'s one life loss, of the Image's printed mana value, with
///   no other entry, move off the stack, cast or copy-producer publication.
/// - Animate Dead: one published cast by `actor`, the Aura's first move
///   after it, from the stack to the battlefield, before the entry and its
///   next one after it (the Aura there at the return), its trigger's one
///   publication between, with that entry as evidence, the Aura as source
///   and `actor` as controller, and nothing of those kinds between that
///   publication and the entry.
/// - The Image's one move after the entry, from the battlefield to the
///   graveyard under `actor`; today it is in the graveyard, its owner's,
///   under its owner.
fn r9e_return_facts_v1(
    game: &GameState,
    actor: PlayerId,
    image: ObjectId,
    route: R9eReturnV1,
) -> Result<(usize, String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let entries = battlefield_entries_v1(game, image);
    let &[entry] = entries.as_slice() else {
        return Err(format!("the Image's battlefield entries {entries:?}"));
    };
    if !matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
            if *controller_before == opponent
    ) {
        return Err(format!(
            "the Image's entry at {entry}: {:?}",
            history.get(entry)
        ));
    }
    let printing = crate::card_def::card_id_by_name(match route {
        R9eReturnV1::Reanimate => "Reanimate",
        R9eReturnV1::AnimateDead => "Animate Dead",
    })
    .unwrap();
    let casts: Vec<(usize, crate::cast_identity_v1::ReceiptV1)> = (0..entry)
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if game.objects.get(receipt.spell).card_def == printing =>
            {
                Some((at, *receipt))
            }
            _ => None,
        })
        .collect();
    let &[(cast_at, receipt)] = casts.as_slice() else {
        return Err(format!("the returning spell's published casts {casts:?}"));
    };
    if receipt.controller != actor {
        return Err(format!(
            "the returning spell's caster {:?}",
            receipt.controller
        ));
    }
    let marks: Vec<usize> = (0..entry)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::Targeted { target, targeting_stack_item, .. })
                    if *target == image || *targeting_stack_item == receipt.stack_item_id
            )
        })
        .collect();
    if !marks.is_empty() {
        return Err(format!(
            "Targeted rows naming the Image or of the spell's identity before the entry: {marks:?}"
        ));
    }
    let names = |range: std::ops::Range<usize>| -> Vec<String> {
        range.map(|at| r9e_row_name_v1(game, at)).collect()
    };
    let interfering = |range: std::ops::Range<usize>| -> Vec<usize> {
        range
            .filter(|&at| r9e_interferes_v1(history.get(at)))
            .collect()
    };
    let (evidence, summary) = match route {
        R9eReturnV1::Reanimate => {
            let spell = receipt.spell;
            let before = r9e_moves_v1(game, spell, cast_at..entry);
            let after = r9e_moves_v1(game, spell, entry + 1..history.len());
            let Some(&resolved) = after.first() else {
                return Err("the spell never left the stack".into());
            };
            if !before.is_empty()
                || !matches!(
                    history.get(resolved),
                    Some(CommittedEvent::ZoneChange {
                        from: Zone::Stack,
                        to: Zone::Graveyard,
                        ..
                    })
                )
            {
                return Err(format!(
                    "the spell's moves {before:?} before the entry and {after:?} after it"
                ));
            }
            let value = i32::from(
                crate::card_def::CARD_DEFS[usize::from(game.objects.get(image).card_def)]
                    .mana_value,
            );
            let losses: Vec<usize> = (entry + 1..resolved)
                .filter(|&at| {
                    matches!(
                        history.get(at),
                        Some(CommittedEvent::LifeLoss { player, .. }) if *player == actor
                    )
                })
                .collect();
            let others = interfering(entry + 1..resolved);
            let &[loss] = losses.as_slice() else {
                return Err(format!(
                    "the actor's life losses {losses:?} between the entry and {resolved}"
                ));
            };
            if value <= 0
                || !others.is_empty()
                || !matches!(
                    history.get(loss),
                    Some(CommittedEvent::LifeLoss { amount, .. }) if *amount == value
                )
            {
                return Err(format!(
                    "the life loss {:?} for the Image's mana value {value}, other rows {others:?}",
                    history.get(loss)
                ));
            }
            (
                loss,
                format!(
                    "Reanimate cast at {cast_at} by {:?} (stack generation {}), on the stack at \
                     the Image's entry at {entry}, then rows {:?}, the actor's life loss of \
                     {value} at {loss}, the spell from the stack to the graveyard at {resolved}",
                    receipt.controller,
                    receipt.stack_zone_change_count,
                    names(entry + 1..resolved)
                ),
            )
        }
        R9eReturnV1::AnimateDead => {
            let aura = receipt.spell;
            let moves = r9e_moves_v1(game, aura, cast_at..history.len());
            let (Some(&aura_entry), Some(&aura_left)) = (moves.first(), moves.get(1)) else {
                return Err(format!("the Aura's moves {moves:?}"));
            };
            if aura_entry >= entry
                || aura_left <= entry
                || !matches!(
                    history.get(aura_entry),
                    Some(CommittedEvent::ZoneChange {
                        from: Zone::Stack,
                        to: Zone::Battlefield,
                        ..
                    })
                )
            {
                return Err(format!(
                    "the Aura's moves {moves:?} around the Image's entry at {entry}"
                ));
            }
            let publications: Vec<usize> = (aura_entry + 1..entry)
                .filter(|&at| {
                    matches!(
                        history.get(at),
                        Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                            if publication.source.source == aura
                                && publication.evidence_at == aura_entry
                                && publication.source.controller == actor
                    )
                })
                .collect();
            let &[published] = publications.as_slice() else {
                return Err(format!("the Aura's trigger publications {publications:?}"));
            };
            let others = interfering(published + 1..entry);
            if !others.is_empty() {
                return Err(format!(
                    "rows {others:?} between the publication and the entry"
                ));
            }
            (
                published,
                format!(
                    "Animate Dead cast at {cast_at} by {:?}, the Aura's entry at {aura_entry}, \
                     its trigger published at {published} by the actor with that entry as \
                     evidence, then rows {:?}, the Image's entry at {entry}, the Aura's next \
                     move at {aura_left}",
                    receipt.controller,
                    names(published + 1..entry)
                ),
            )
        }
    };
    let after = r9e_moves_v1(game, image, entry + 1..history.len());
    let &[left] = after.as_slice() else {
        return Err(format!("the Image's moves after its entry {after:?}"));
    };
    let live = game.objects.get(image);
    if !matches!(
        history.get(left),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield,
            to: Zone::Graveyard,
            controller_before,
            ..
        }) if *controller_before == actor
    ) || live.zone != Zone::Graveyard
        || live.controller != opponent
        || live.owner != opponent
    {
        return Err(format!(
            "the Image's departure at {left}: {:?}; today {:?} under {:?}, owner {:?}",
            history.get(left),
            live.zone,
            live.controller,
            live.owner
        ));
    }
    Ok((
        evidence,
        format!(
            "{summary}; no Targeted row naming the Image or of the spell's identity before the \
             entry; the Image left the battlefield at {left} under the actor, today in the \
             graveyard at generation {} under {:?}, owner {:?}",
            live.zone_change_count, live.controller, live.owner
        ),
    ))
}

/// Rulings 1229-1241: `r9e_return_facts_v1` on `game`, printed and recorded
/// as one verdict (a diagnostic, never stopping the test, so the genuine
/// verdicts are always reached), or a wrong "not reached" when there is no
/// game. The position of the return's evidence row when the facts hold.
fn r9e_facts_verdict_v1(
    wrong: &mut Vec<String>,
    label: &str,
    game: &Result<GameState, String>,
    actor: PlayerId,
    image: ObjectId,
    route: R9eReturnV1,
) -> Option<usize> {
    let (line, evidence) = match game {
        Ok(game) => match r9e_return_facts_v1(game, actor, image, route) {
            Ok((evidence, summary)) => (format!("ok {label}: {summary}"), Some(evidence)),
            Err(differs) => (format!("WRONG {label}: facts differ: {differs}"), None),
        },
        Err(reason) => (format!("WRONG {label}: not reached: {reason}"), None),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    evidence
}

/// Rulings 1229-1241: one edit of a finished departed game at the return's
/// evidence row: its label, the edit (given that row's position) and
/// whether it must be refused (else it must hold: a restored positive).
type R9eEditV1<'a> = (&'a str, &'a dyn Fn(&GameState, usize) -> GameState, bool);

/// Rulings 1229-1241: each edit's verdict on `finished`, or a wrong "not
/// reached" naming why there is no finished game, or that there is no
/// evidence row (the facts differed).
fn r9e_edit_verdicts_v1(
    wrong: &mut Vec<String>,
    finished: &Result<GameState, String>,
    evidence: Option<usize>,
    edits: &[R9eEditV1<'_>],
) {
    for &(label, apply, refuse) in edits {
        let reason = match (finished, evidence) {
            (Ok(game), Some(at)) => {
                verdict_v1(wrong, label, &apply(game, at), refuse);
                continue;
            }
            (Err(reason), _) => reason.clone(),
            (Ok(_), None) => "the return's facts differ".to_string(),
        };
        let line = format!("WRONG {label}: not reached: {reason}");
        println!("{line}");
        wrong.push(line);
    }
}

/// Rulings 1229-1241: the borrowed Image game (`r9_borrowed_image_v1`)
/// played on as for borrowed 2: on the opponent's next turn it plays a
/// Forest and its Wasteland makes the Image leave to its owner, then play
/// reaches `actor`'s next main phase. A setup refusal, halt or panic is the
/// reason there is no game.
fn r9e_borrowed_departed_v1(
    standing: &GameState,
    actor: PlayerId,
    image: ObjectId,
    wasteland: ObjectId,
) -> Result<GameState, String> {
    let opponent = actor.opponent();
    continued_v1(standing, |game| {
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == opponent
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        let forest = put(game, opponent, "Forest", Zone::Hand);
        act_v1(game, Action::PlayLand(forest));
        activate_v1(game, wasteland, 0, &[Target::Object(image)]);
        settle_choosing_v1(game, None);
        let live = game.objects.get(image);
        if live.zone == Zone::Battlefield || live.controller != opponent {
            return Err(format!(
                "setup: the Image did not leave to its owner: {:?}, {:?}",
                live.zone, live.controller
            ));
        }
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        Ok(())
    })
}

/// Rulings 1229-1241: the Animate Dead game (`r9b_animated_image_v1`, the
/// Image sacrificed naturally) played on as for animate dead 2: the
/// opponent plays a Forest on its turn, then play reaches `actor`'s next
/// main phase. A setup halt or panic is the reason there is no game.
fn r9e_animated_next_turn_v1(settled: &GameState, actor: PlayerId) -> Result<GameState, String> {
    let opponent = actor.opponent();
    continued_v1(settled, |game| {
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == opponent
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        let forest = put(game, opponent, "Forest", Zone::Hand);
        act_v1(game, Action::PlayLand(forest));
        let turn = game.turn;
        run_until_v1(
            game,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        Ok(())
    })
}

/// Rulings 1229-1241: `game` with the opponent's Forest entry (its land
/// play) rewritten as a return from its graveyard, and an unexplained Green
/// Insect token for `actor` after it: no return of the actor's explains
/// that later land, so nothing funds the token.
fn r9e_forest_returned_v1(game: &GameState, actor: PlayerId) -> GameState {
    let forest = crate::card_def::card_id_by_name("Forest").unwrap();
    let insect =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let history = &game.engine.event_history;
    let at = (0..history.len())
        .rev()
        .find(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Hand,
                    to: Zone::Battlefield,
                    controller_before,
                }) if *controller_before == actor.opponent()
                    && game.objects.get(*object).card_def == forest
            )
        })
        .expect("the opponent's Forest entry");
    let mut altered = with_history_row_v1(game, at, |row| {
        row["ZoneChange"]["from"] = serde_json::to_value(Zone::Graveyard).unwrap();
    });
    crate::event::propose_and_commit(
        &mut altered,
        crate::event::ProposedEvent::create_token(insect, actor),
    );
    altered
}

/// Rulings 1229-1241, the Reanimate route of the R9E stop (borrowed 2): the
/// borrowed Image game played on as for borrowed 2
/// (`r9e_borrowed_departed_v1`), the Image gone back to its owner.
/// - Reanimate return facts: the actual history's entry, marker, return and
///   departure facts (`r9e_return_facts_v1`), one diagnostic verdict that
///   never stops the test.
/// - Reanimate return 1: the Metamorph copying the paid copy holds:
///   Reanimate's published cast, the Image's graveyard incarnation from that
///   cast to the entry and the spell's resolution there (its caster's life
///   loss of the Image's mana value, then its move off the stack) put the
///   Image onto the battlefield under the actor's control, whatever the
///   entry's `controller_before` and the departed card's controller now.
/// - Reanimate return 2 and 3 (refused): that life loss replaced by an
///   unrelated row (the spell merely on the stack at the entry), or one more
///   than the Image's mana value (an unrelated loss).
/// - Reanimate return 4 (refused): the opponent's later Forest entry
///   rewritten as a return from its graveyard, with an unexplained Green
///   Insect token for the actor: Reanimate's earlier return explains no
///   later land.
/// - Reanimate return 5 (held): that life loss row rewritten unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9e_eternal_reanimate_return_controller() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (standing, [image, paid, wasteland]) = r9_borrowed_image_v1(actor);
    let departed = r9e_borrowed_departed_v1(&standing, actor, image, wasteland);
    let loss = r9e_facts_verdict_v1(
        &mut wrong,
        "reanimate return facts",
        &departed,
        actor,
        image,
        R9eReturnV1::Reanimate,
    );
    let finished = departed.and_then(|game| reanimated_v1(&game, actor, paid));
    finished_verdicts_v1(
        &mut wrong,
        "reanimate return 1: the Wasteland made the Image leave, the Metamorph copying the paid \
         copy",
        &finished,
        &[],
    );
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let more: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            let amount = row["LifeLoss"]["amount"].as_i64().unwrap();
            row["LifeLoss"]["amount"] = (amount + 1).into();
        })
    };
    let forest: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r9e_forest_returned_v1(game, actor);
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        loss,
        &[
            (
                "reanimate return 2: Reanimate's life loss replaced by an unrelated row",
                unrelated,
                true,
            ),
            (
                "reanimate return 3: Reanimate's life loss one more than the Image's mana value",
                more,
                true,
            ),
            (
                "reanimate return 4: the opponent's Forest entry rewritten as a return from its \
                 graveyard, with an unexplained Green Insect token for the actor",
                forest,
                true,
            ),
            (
                "reanimate return 5: Reanimate's life loss row rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1229-1241, the Animate Dead route of the R9E stop (animate dead
/// 1 and 2): the Animate Dead game (`r9b_animated_image_v1`, the Image
/// sacrificed naturally) played on as for animate dead 2
/// (`r9e_animated_next_turn_v1`: the opponent's Forest, the actor's next
/// turn).
/// - Animate dead return facts: as for Reanimate (`r9e_return_facts_v1`).
/// - Animate dead return 1: the Metamorph copying the paid copy holds: the
///   Aura's published cast, the Image's graveyard incarnation from that
///   cast to the entry, the Aura's entry, its trigger's publication bound to
///   that entry, that Aura incarnation and the caster, nothing between it
///   and the Image's entry, and the Aura still there at the entry.
/// - Animate dead return 2 and 3 (refused): the trigger's publication
///   naming the row before the Aura's entry as its evidence (stale), or
///   under the opponent's control (a contradicting controller).
/// - Animate dead return 4 (refused): as reanimate return 4.
/// - Animate dead return 5 (held): the trigger's publication rewritten
///   unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9e_eternal_animate_dead_return_controller() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let image_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE).unwrap();
    let (settled, paid) = r9b_animated_image_v1(actor);
    let images: Vec<ObjectId> = settled
        .objects
        .iter()
        .filter(|(_, live)| live.card_def == image_def && live.owner == opponent)
        .map(|(id, _)| id)
        .collect();
    let &[image] = images.as_slice() else {
        panic!("setup: the opponent's one Phantasmal Image: {images:?}");
    };
    let next_turn = r9e_animated_next_turn_v1(&settled, actor);
    let published = r9e_facts_verdict_v1(
        &mut wrong,
        "animate dead return facts",
        &next_turn,
        actor,
        image,
        R9eReturnV1::AnimateDead,
    );
    let finished = next_turn.and_then(|game| reanimated_v1(&game, actor, paid));
    finished_verdicts_v1(
        &mut wrong,
        "animate dead return 1: the Image sacrificed naturally and the opponent played a Forest, \
         the Metamorph copying the paid copy on the actor's next turn",
        &finished,
        &[],
    );
    let stale: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            let evidence = &mut row["CopyProducerAbilityPublishedV1"]["publication"]["evidence_at"];
            let aura_entry = evidence.as_u64().unwrap();
            *evidence = (aura_entry - 1).into();
        })
    };
    let opposing: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["CopyProducerAbilityPublishedV1"]["publication"]["source"]["controller"] =
                serde_json::to_value(opponent).unwrap();
        })
    };
    let forest: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r9e_forest_returned_v1(game, actor);
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        published,
        &[
            (
                "animate dead return 2: the trigger's publication naming the row before the \
                 Aura's entry as its evidence",
                stale,
                true,
            ),
            (
                "animate dead return 3: the trigger's publication under the opponent's control",
                opposing,
                true,
            ),
            (
                "animate dead return 4: the opponent's Forest entry rewritten as a return from \
                 its graveyard, with an unexplained Green Insect token for the actor",
                forest,
                true,
            ),
            (
                "animate dead return 5: the trigger's publication rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1242-1254: the Animate Dead game of `r9b_animated_image_v1`,
/// played the same way to Animate Dead's cast, with a completed response:
/// at the first priority after the Aura's entry, its trigger waiting on the
/// stack and the opponent's Image still in its graveyard, `actor` casts
/// Dark Ritual and the players pass, so it resolves first. The trigger then
/// returns the Image as a copy of Creeping Tar Pit, Animate Dead's leave
/// trigger sacrifices it and `actor` pays for the copy of the Elves, as
/// before, and play settles. Returns that game, or why there is none (a
/// setup panic or a halt in play), and the Image.
fn r9f_ritual_response_v1(actor: PlayerId) -> (Result<GameState, String>, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Graveyard);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let settled = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        add_mana_v1(
            state,
            actor,
            &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
        );
        activate_v1(state, tar_pit, 0, &[]);
        settle_choosing_v1(state, None);
        let animate = put(state, actor, "Animate Dead", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        cast_v1(state, animate, &[Target::Object(image)]);
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && state.stack.iter().any(|item| {
                        item.source == animate
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
                    && state.objects.get(image).zone == Zone::Graveyard
            },
            |_, _| None,
        );
        let ritual = put(state, actor, "Dark Ritual", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
        cast_v1(state, ritual, &[]);
        entry_choosing_v1(state, image, tar_pit, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.iter().any(|item| item.source == nantuko)
        });
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, image)
}

/// Rulings 1242-1254: the facts of the Dark Ritual response game
/// (`r9f_ritual_response_v1`, played on as for animate dead 2), read from
/// the actual history: the positions of the trigger's publication and of
/// the Ritual's move off the stack, and a summary, or the first fact that
/// differs.
/// - The Image's one entry, from the opponent's graveyard with its
///   `controller_before` the opponent, and no move of the Image from
///   Animate Dead's cast to it.
/// - Animate Dead's one cast by `actor`; the Aura's first move after it,
///   from the stack to the battlefield, before the entry and its next one
///   after it (one Aura incarnation throughout); the trigger's one
///   publication between, with that entry as evidence and `actor` as
///   controller.
/// - Dark Ritual's one cast by `actor` after the publication, its bare cast
///   right after, its one move, from the stack to the graveyard, before the
///   Image's entry, and nothing else between the publication and the entry
///   that could stand for another return, cast or resolution.
/// - The Image's sacrifice by `actor` and its one move after the entry,
///   from the battlefield to the graveyard under `actor`; one paid copy of
///   the Elves created after the entry; today the Image is in the
///   graveyard, its owner's, under its owner.
fn r9f_response_facts_v1(
    game: &GameState,
    actor: PlayerId,
    image: ObjectId,
) -> Result<(usize, usize, String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let casts = |printing: u16| -> Vec<(usize, crate::cast_identity_v1::ReceiptV1)> {
        (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if game.objects.get(receipt.spell).card_def == printing =>
                {
                    Some((at, *receipt))
                }
                _ => None,
            })
            .collect()
    };
    let entries = battlefield_entries_v1(game, image);
    let &[entry] = entries.as_slice() else {
        return Err(format!("the Image's battlefield entries {entries:?}"));
    };
    if !matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
            if *controller_before == opponent
    ) {
        return Err(format!(
            "the Image's entry at {entry}: {:?}",
            history.get(entry)
        ));
    }
    let animate_casts = casts(card("Animate Dead"));
    let &[(animate_at, animate)] = animate_casts.as_slice() else {
        return Err(format!("Animate Dead's published casts {animate_casts:?}"));
    };
    let ritual_casts = casts(card("Dark Ritual"));
    let &[(ritual_at, ritual)] = ritual_casts.as_slice() else {
        return Err(format!("Dark Ritual's published casts {ritual_casts:?}"));
    };
    if animate.controller != actor
        || ritual.controller != actor
        || animate_at >= entry
        || !r9e_moves_v1(game, image, animate_at..entry).is_empty()
    {
        return Err(format!(
            "the casters {:?} and {:?}, Animate Dead cast at {animate_at}, the Image's moves \
             before its entry at {entry}",
            animate.controller, ritual.controller
        ));
    }
    let aura_moves = r9e_moves_v1(game, animate.spell, animate_at..history.len());
    let (Some(&aura_entry), Some(&aura_left)) = (aura_moves.first(), aura_moves.get(1)) else {
        return Err(format!("the Aura's moves {aura_moves:?}"));
    };
    if aura_entry >= entry
        || aura_left <= entry
        || !matches!(
            history.get(aura_entry),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Stack,
                to: Zone::Battlefield,
                ..
            })
        )
    {
        return Err(format!(
            "the Aura's moves {aura_moves:?} around the Image's entry at {entry}"
        ));
    }
    let publications: Vec<usize> = (aura_entry + 1..entry)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                    if publication.source.source == animate.spell
                        && publication.evidence_at == aura_entry
                        && publication.source.controller == actor
            )
        })
        .collect();
    let &[published] = publications.as_slice() else {
        return Err(format!("the Aura's trigger publications {publications:?}"));
    };
    let ritual_moves = r9e_moves_v1(game, ritual.spell, ritual_at..history.len());
    let &[ritual_left] = ritual_moves.as_slice() else {
        return Err(format!("Dark Ritual's moves {ritual_moves:?}"));
    };
    let others: Vec<usize> = (published + 1..entry)
        .filter(|&at| {
            r9e_interferes_v1(history.get(at))
                && at != ritual_at
                && at != ritual_at + 1
                && at != ritual_left
        })
        .collect();
    if ritual_at <= published
        || ritual_left >= entry
        || !matches!(
            history.get(ritual_at + 1),
            Some(CommittedEvent::SpellCast { spell, .. }) if *spell == ritual.spell
        )
        || !matches!(
            history.get(ritual_left),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Stack,
                to: Zone::Graveyard,
                ..
            })
        )
        || !others.is_empty()
    {
        return Err(format!(
            "Dark Ritual cast at {ritual_at}, its move at {ritual_left}, the publication at \
             {published}, the entry at {entry}, other rows {others:?}"
        ));
    }
    let after = r9e_moves_v1(game, image, entry + 1..history.len());
    let &[left] = after.as_slice() else {
        return Err(format!("the Image's moves after its entry {after:?}"));
    };
    let sacrificed: Vec<usize> = (entry + 1..left)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::Sacrificed { object, controller_before, .. })
                    if *object == image && *controller_before == actor
            )
        })
        .collect();
    let receipts = token_receipts_v1(game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let live = game.objects.get(image);
    if sacrificed.len() != 1
        || !matches!(
            history.get(left),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                controller_before,
                ..
            }) if *controller_before == actor
        )
        || created <= entry
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || live.zone != Zone::Graveyard
        || live.controller != opponent
        || live.owner != opponent
    {
        return Err(format!(
            "the Image's sacrifices {sacrificed:?} and departure at {left}: {:?}; the paid copy \
             {paid:?} created at {created}; today {:?} under {:?}, owner {:?}",
            history.get(left),
            live.zone,
            live.controller,
            live.owner
        ));
    }
    let names: Vec<String> = (published + 1..entry)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    Ok((
        published,
        ritual_left,
        format!(
            "Animate Dead cast at {animate_at}, the Aura's entry at {aura_entry}, its trigger \
             published at {published}; Dark Ritual cast at {ritual_at} by the actor, from the \
             stack to the graveyard at {ritual_left}; rows from the publication to the Image's \
             entry at {entry} {names:?}; the Aura's next move at {aura_left}; the Image \
             sacrificed at {sacrificed:?} and to the graveyard at {left} under the actor; the \
             paid Elves copy {paid:?} created at {created}; today the Image in the graveyard at \
             generation {} under {:?}, owner {:?}",
            live.zone_change_count, live.controller, live.owner
        ),
    ))
}

/// Rulings 1242-1254: `r9f_response_facts_v1` on `game`, printed and
/// recorded as one verdict (a diagnostic, never stopping the test), or a
/// wrong "not reached" when there is no game. The positions of the
/// trigger's publication and of the Ritual's move off the stack when the
/// facts hold.
fn r9f_facts_verdict_v1(
    wrong: &mut Vec<String>,
    label: &str,
    game: &Result<GameState, String>,
    actor: PlayerId,
    image: ObjectId,
) -> Option<(usize, usize)> {
    let (line, evidence) = match game {
        Ok(game) => match r9f_response_facts_v1(game, actor, image) {
            Ok((published, left, summary)) => {
                (format!("ok {label}: {summary}"), Some((published, left)))
            }
            Err(differs) => (format!("WRONG {label}: facts differ: {differs}"), None),
        },
        Err(reason) => (format!("WRONG {label}: not reached: {reason}"), None),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    evidence
}

/// Rulings 1242-1254: Animate Dead's trigger with a completed response
/// (`r9f_ritual_response_v1`: Dark Ritual cast and resolved while the
/// trigger waits), played on as for animate dead 2
/// (`r9e_animated_next_turn_v1`: the opponent's Forest, the actor's next
/// turn).
/// - Animate dead response facts: the actual history's order, generations,
///   response, sacrifice and paid outcome (`r9f_response_facts_v1`), one
///   diagnostic verdict that never stops the test.
/// - Animate dead response 1: the Metamorph copying the paid copy holds:
///   the completed response leaves the Aura, its bound trigger and the
///   Image's graveyard incarnation intact, and the trigger's resolution put
///   the Image onto the battlefield under the actor's control.
/// - Animate dead response 2 and 3 (refused): the trigger's publication
///   naming the row before the Aura's entry as its evidence (stale), or
///   under the opponent's control (a contradicting controller).
/// - Animate dead response 4 (refused): Dark Ritual's move off the stack
///   replaced by an unrelated row: the Image's entry then lies within an
///   unfinished response, not the trigger's resolution.
/// - Animate dead response 5 (refused): an unexplained Green Insect token
///   for the actor.
/// - Animate dead response 6 (held): the trigger's publication rewritten
///   unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9f_eternal_animate_dead_response() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (settled, image) = r9f_ritual_response_v1(actor);
    let next_turn = settled.and_then(|game| r9e_animated_next_turn_v1(&game, actor));
    let evidence = r9f_facts_verdict_v1(
        &mut wrong,
        "animate dead response facts",
        &next_turn,
        actor,
        image,
    );
    let finished = next_turn.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        "animate dead response 1: Dark Ritual resolved while the trigger waited, the Image \
         sacrificed naturally and the opponent played a Forest, the Metamorph copying the paid \
         copy on the actor's next turn",
        &finished,
        &[],
    );
    let stale: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            let evidence = &mut row["CopyProducerAbilityPublishedV1"]["publication"]["evidence_at"];
            let aura_entry = evidence.as_u64().unwrap();
            *evidence = (aura_entry - 1).into();
        })
    };
    let opposing: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["CopyProducerAbilityPublishedV1"]["publication"]["source"]["controller"] =
                serde_json::to_value(opponent).unwrap();
        })
    };
    let unfinished: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let published = evidence.map(|(published, _)| published);
    let ritual_left = evidence.map(|(_, left)| left);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        published,
        &[
            (
                "animate dead response 2: the trigger's publication naming the row before the \
                 Aura's entry as its evidence",
                stale,
                true,
            ),
            (
                "animate dead response 3: the trigger's publication under the opponent's control",
                opposing,
                true,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        ritual_left,
        &[(
            "animate dead response 4: Dark Ritual's move off the stack replaced by an unrelated \
             row",
            unfinished,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        published,
        &[
            (
                "animate dead response 5: an unexplained Green Insect token for the actor",
                unexplained,
                true,
            ),
            (
                "animate dead response 6: the trigger's publication rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1255-1268: the object named `name` owned by `owner` in `game`.
fn r9g_named_v1(game: &GameState, name: &str, owner: PlayerId) -> Option<ObjectId> {
    let definition = crate::card_def::card_id_by_name(name)?;
    game.objects
        .iter()
        .find(|(_, live)| live.card_def == definition && live.owner == owner)
        .map(|(id, _)| id)
}

/// Rulings 1255-1268: the Animate Dead game of `r9b_animated_image_v1`,
/// played the same way to Animate Dead's cast, with `actor`'s Goblin Welder
/// and the opponent's Mind Stone on the battlefield and its Sol Ring in its
/// graveyard from the start, and a completed ability response: at the first
/// priority after the Aura's entry, its trigger waiting on the stack and the
/// opponent's Image still in its graveyard, `actor` activates the Welder
/// targeting Mind Stone and Sol Ring and the players pass, so the exchange
/// resolves first. The trigger then returns the Image as a copy of Creeping
/// Tar Pit, Animate Dead's leave trigger sacrifices it and `actor` pays for
/// the copy of the Elves, as before, and play settles. Returns that game, or
/// why there is none (a setup panic or a halt in play), and the Image.
fn r9g_welder_response_v1(actor: PlayerId) -> (Result<GameState, String>, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Graveyard);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let welder = put(&mut state, actor, "Goblin Welder", Zone::Battlefield);
    let stone = put(&mut state, opponent, "Mind Stone", Zone::Battlefield);
    let ring = put(&mut state, opponent, "Sol Ring", Zone::Graveyard);
    let settled = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        add_mana_v1(
            state,
            actor,
            &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
        );
        activate_v1(state, tar_pit, 0, &[]);
        settle_choosing_v1(state, None);
        let animate = put(state, actor, "Animate Dead", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        cast_v1(state, animate, &[Target::Object(image)]);
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && state.stack.iter().any(|item| {
                        item.source == animate
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
                    && state.objects.get(image).zone == Zone::Graveyard
            },
            |_, _| None,
        );
        activate_v1(
            state,
            welder,
            0,
            &[Target::Object(stone), Target::Object(ring)],
        );
        entry_choosing_v1(state, image, tar_pit, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.iter().any(|item| item.source == nantuko)
        });
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, image)
}

/// Rulings 1255-1268: the facts of the Goblin Welder response game
/// (`r9g_welder_response_v1`, played on as for animate dead 2), read from
/// the actual history: the positions of the trigger's publication and of
/// the Welder's, and a summary, or the first fact that differs.
/// - The Image's one entry, from the opponent's graveyard with its
///   `controller_before` the opponent, and no move of the Image from
///   Animate Dead's cast to it.
/// - Animate Dead's one cast by `actor`; the Aura's first move after it,
///   from the stack to the battlefield, before the entry and its next one
///   after it (one Aura incarnation throughout); the trigger's one
///   publication between, with that entry as evidence and `actor` as
///   controller.
/// - After that publication and before the entry: the Welder's tap and its
///   one publication by `actor` naming Mind Stone and Sol Ring, the
///   opponent's sacrifice of Mind Stone and its move to the graveyard, and
///   Sol Ring's return from the opponent's graveyard; no cast, no other
///   publication, no other return and no step boundary.
/// - The Image's sacrifice by `actor` and its one move after the entry,
///   from the battlefield to the graveyard under `actor`; one paid copy of
///   the Elves created after the entry; today the Image is in the
///   graveyard, its owner's, under its owner.
fn r9g_welder_facts_v1(
    game: &GameState,
    actor: PlayerId,
    image: ObjectId,
) -> Result<(usize, usize, String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let (Some(welder), Some(stone), Some(ring)) = (
        r9g_named_v1(game, "Goblin Welder", actor),
        r9g_named_v1(game, "Mind Stone", opponent),
        r9g_named_v1(game, "Sol Ring", opponent),
    ) else {
        return Err("the Welder, Mind Stone or Sol Ring is missing".into());
    };
    let entries = battlefield_entries_v1(game, image);
    let &[entry] = entries.as_slice() else {
        return Err(format!("the Image's battlefield entries {entries:?}"));
    };
    if !matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
            if *controller_before == opponent
    ) {
        return Err(format!(
            "the Image's entry at {entry}: {:?}",
            history.get(entry)
        ));
    }
    let animate_casts: Vec<(usize, crate::cast_identity_v1::ReceiptV1)> = (0..entry)
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if game.objects.get(receipt.spell).card_def == card("Animate Dead") =>
            {
                Some((at, *receipt))
            }
            _ => None,
        })
        .collect();
    let &[(animate_at, animate)] = animate_casts.as_slice() else {
        return Err(format!("Animate Dead's published casts {animate_casts:?}"));
    };
    if animate.controller != actor || !r9e_moves_v1(game, image, animate_at..entry).is_empty() {
        return Err(format!(
            "Animate Dead cast at {animate_at} by {:?}, the Image's moves before its entry at \
             {entry}",
            animate.controller
        ));
    }
    let aura_moves = r9e_moves_v1(game, animate.spell, animate_at..history.len());
    let (Some(&aura_entry), Some(&aura_left)) = (aura_moves.first(), aura_moves.get(1)) else {
        return Err(format!("the Aura's moves {aura_moves:?}"));
    };
    if aura_entry >= entry
        || aura_left <= entry
        || !matches!(
            history.get(aura_entry),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Stack,
                to: Zone::Battlefield,
                ..
            })
        )
    {
        return Err(format!(
            "the Aura's moves {aura_moves:?} around the Image's entry at {entry}"
        ));
    }
    let publications_of = |source: ObjectId, from: usize| -> Vec<usize> {
        (from..entry)
            .filter(|&at| {
                matches!(
                    history.get(at),
                    Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                        if publication.source.source == source
                            && publication.source.controller == actor
                )
            })
            .collect()
    };
    let published_list = publications_of(animate.spell, aura_entry + 1);
    let &[published] = published_list.as_slice() else {
        return Err(format!(
            "the Aura's trigger publications {published_list:?}"
        ));
    };
    let welded_list = publications_of(welder, published + 1);
    let &[welded] = welded_list.as_slice() else {
        return Err(format!("the Welder's publications {welded_list:?}"));
    };
    let find = |from: usize, test: &dyn Fn(&CommittedEvent) -> bool| -> Vec<usize> {
        (from..entry)
            .filter(|&at| history.get(at).is_some_and(test))
            .collect()
    };
    let aura_evidence = matches!(
        history.get(published),
        Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
            if publication.evidence_at == aura_entry
    );
    let welder_targets = matches!(
        history.get(welded),
        Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
            if publication.targets == [Target::Object(stone), Target::Object(ring)]
    );
    let tapped = find(
        published + 1,
        &|event| matches!(event, CommittedEvent::Tap { object } if *object == welder),
    );
    let sacrificed_stone = find(welded + 1, &|event| {
        matches!(event, CommittedEvent::Sacrificed { object, controller_before, .. }
            if *object == stone && *controller_before == opponent)
    });
    let stone_moves = r9e_moves_v1(game, stone, published + 1..entry);
    let ring_moves = r9e_moves_v1(game, ring, published + 1..entry);
    let casts = find(published + 1, &|event| {
        matches!(
            event,
            CommittedEvent::PublishedCastIdentityV1 { .. } | CommittedEvent::SpellCast { .. }
        )
    });
    let publications = find(published + 1, &|event| {
        matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { .. })
    });
    let returns = find(published + 1, &|event| {
        matches!(
            event,
            CommittedEvent::ZoneChange {
                from: Zone::Graveyard,
                to: Zone::Battlefield,
                ..
            }
        )
    });
    let boundaries = find(published + 1, &crate::copy_entry_v1::is_step_boundary);
    let exchanged = matches!(stone_moves.as_slice(), &[at] if at > welded && matches!(
        history.get(at),
        Some(CommittedEvent::ZoneChange { from: Zone::Battlefield, to: Zone::Graveyard, .. })
    )) && matches!(ring_moves.as_slice(), &[at] if at > welded && matches!(
        history.get(at),
        Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, to: Zone::Battlefield, controller_before, .. })
            if *controller_before == opponent
    ));
    if !aura_evidence
        || !welder_targets
        || tapped.len() != 1
        || tapped[0] > welded
        || sacrificed_stone.len() != 1
        || !exchanged
        || !casts.is_empty()
        || publications != [welded]
        || returns != ring_moves
        || !boundaries.is_empty()
    {
        return Err(format!(
            "the trigger published at {published} (bound to the Aura's entry {aura_evidence}), \
             the Welder's publication at {welded} (naming Mind Stone and Sol Ring \
             {welder_targets}), its taps {tapped:?}, Mind Stone sacrificed {sacrificed_stone:?} \
             and moved {stone_moves:?}, Sol Ring moved {ring_moves:?}, casts {casts:?}, \
             publications {publications:?}, returns {returns:?}, step boundaries {boundaries:?}"
        ));
    }
    let after = r9e_moves_v1(game, image, entry + 1..history.len());
    let &[left] = after.as_slice() else {
        return Err(format!("the Image's moves after its entry {after:?}"));
    };
    let sacrificed: Vec<usize> = (entry + 1..left)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::Sacrificed { object, controller_before, .. })
                    if *object == image && *controller_before == actor
            )
        })
        .collect();
    let receipts = token_receipts_v1(game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let live = game.objects.get(image);
    if sacrificed.len() != 1
        || !matches!(
            history.get(left),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                controller_before,
                ..
            }) if *controller_before == actor
        )
        || created <= entry
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || live.zone != Zone::Graveyard
        || live.controller != opponent
        || live.owner != opponent
    {
        return Err(format!(
            "the Image's sacrifices {sacrificed:?} and departure at {left}: {:?}; the paid copy \
             {paid:?} created at {created}; today {:?} under {:?}, owner {:?}",
            history.get(left),
            live.zone,
            live.controller,
            live.owner
        ));
    }
    let names: Vec<String> = (published + 1..entry)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    Ok((
        published,
        welded,
        format!(
            "Animate Dead cast at {animate_at}, the Aura's entry at {aura_entry}, its trigger \
             published at {published}; the Welder tapped at {} and published at {welded} naming \
             Mind Stone and Sol Ring; Mind Stone sacrificed at {} and moved at {}, Sol Ring \
             returned at {}; rows from the trigger's publication to the Image's entry at \
             {entry} {names:?}; the Aura's next move at {aura_left}; the Image sacrificed at \
             {sacrificed:?} and to the graveyard at {left} under the actor; the paid Elves copy \
             {paid:?} created at {created}; today the Image in the graveyard at generation {} \
             under {:?}, owner {:?}",
            tapped[0],
            sacrificed_stone[0],
            stone_moves[0],
            ring_moves[0],
            live.zone_change_count,
            live.controller,
            live.owner
        ),
    ))
}

/// Rulings 1255-1268: Animate Dead's trigger with a completed ability
/// response (`r9g_welder_response_v1`: the actor's Goblin Welder exchanges
/// the opponent's Mind Stone for its Sol Ring while the trigger waits),
/// played on as for animate dead 2 (`r9e_animated_next_turn_v1`).
/// - Animate dead welder facts: the actual history's order, generations,
///   response, exchange, sacrifice and paid outcome (`r9g_welder_facts_v1`),
///   one diagnostic verdict that never stops the test.
/// - Animate dead welder 1: the Metamorph copying the paid copy holds: the
///   completed exchange leaves the Aura, its bound trigger and the Image's
///   graveyard incarnation intact, and the trigger's resolution put the
///   Image onto the battlefield under the actor's control.
/// - Animate dead welder 2 and 3 (refused): the trigger's publication
///   naming the row before the Aura's entry as its evidence (stale), or
///   under the opponent's control (contradicting).
/// - Animate dead welder 4 (refused): the Welder's publication naming the
///   Image as its graveyard target: that response could have returned it.
/// - Animate dead welder 5 (refused): the Welder's publication naming Mind
///   Stone twice: Sol Ring's return is then explained by no response, so
///   it could be the trigger's.
/// - Animate dead welder 6 (refused): an unexplained Green Insect token for
///   the actor.
/// - Animate dead welder 7 (held): the trigger's publication rewritten
///   unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9g_eternal_animate_dead_welder_response() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (settled, image) = r9g_welder_response_v1(actor);
    let next_turn = settled.and_then(|game| r9e_animated_next_turn_v1(&game, actor));
    let (evidence, line) = match &next_turn {
        Ok(game) => match r9g_welder_facts_v1(game, actor, image) {
            Ok((published, welded, summary)) => (
                Some((published, welded)),
                format!("ok animate dead welder facts: {summary}"),
            ),
            Err(differs) => (
                None,
                format!("WRONG animate dead welder facts: facts differ: {differs}"),
            ),
        },
        Err(reason) => (
            None,
            format!("WRONG animate dead welder facts: not reached: {reason}"),
        ),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_turn.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        "animate dead welder 1: the Welder's exchange resolved while the trigger waited, the \
         Image sacrificed naturally and the opponent played a Forest, the Metamorph copying the \
         paid copy on the actor's next turn",
        &finished,
        &[],
    );
    let stale: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            let evidence = &mut row["CopyProducerAbilityPublishedV1"]["publication"]["evidence_at"];
            let aura_entry = evidence.as_u64().unwrap();
            *evidence = (aura_entry - 1).into();
        })
    };
    let opposing: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["CopyProducerAbilityPublishedV1"]["publication"]["source"]["controller"] =
                serde_json::to_value(opponent).unwrap();
        })
    };
    let names_image: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["CopyProducerAbilityPublishedV1"]["publication"]["targets"][1] =
                serde_json::to_value(Target::Object(image)).unwrap();
        })
    };
    let stone_twice: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            let targets = &mut row["CopyProducerAbilityPublishedV1"]["publication"]["targets"];
            targets[1] = targets[0].clone();
        })
    };
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let published = evidence.map(|(published, _)| published);
    let welded = evidence.map(|(_, welded)| welded);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        published,
        &[
            (
                "animate dead welder 2: the trigger's publication naming the row before the \
                 Aura's entry as its evidence",
                stale,
                true,
            ),
            (
                "animate dead welder 3: the trigger's publication under the opponent's control",
                opposing,
                true,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        welded,
        &[
            (
                "animate dead welder 4: the Welder's publication naming the Image as its \
                 graveyard target",
                names_image,
                true,
            ),
            (
                "animate dead welder 5: the Welder's publication naming Mind Stone twice, Sol \
                 Ring's return explained by no response",
                stone_twice,
                true,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        published,
        &[
            (
                "animate dead welder 6: an unexplained Green Insect token for the actor",
                unexplained,
                true,
            ),
            (
                "animate dead welder 7: the trigger's publication rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1255-1268, the later-incarnation witness. `actor` bestows
/// Springheart Nantuko on Llanowar Elves and plays a Forest, paying for the
/// landfall copy of the Elves (one genuine paid copy). On the opponent's
/// turn it casts its Phantasmal Image; `actor` animates Creeping Tar Pit in
/// response and the Image enters as a copy of Tar Pit: a land of the
/// opponent's, entering from the stack under the opponent. On `actor`'s next
/// turn its Wasteland targets the Image, which goes to the opponent's
/// graveyard. Returns that game (the Image departed), or why there is none,
/// and that game after `actor` reanimates the Image as a copy of the Elves
/// (a later, nonland incarnation under `actor`, the actor's Reanimate paying
/// its life), or why there is none, and the Image.
fn r9g_opposing_image_v1(
    actor: PlayerId,
) -> (
    Result<GameState, String>,
    Result<GameState, String>,
    ObjectId,
) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let wasteland = put(&mut state, actor, "Wasteland", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Hand);
    let tar_pit_def = state.objects.get(tar_pit).card_def;
    let elves_def = state.objects.get(elves).card_def;
    let departed = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        springheart_landfall_v1(state, actor, false);
        let turn = state.turn;
        run_until_v1(
            state,
            |state, decision| {
                state.active_player == opponent
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        add_mana_v1(state, opponent, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        cast_v1(state, image, &[]);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && state.stack.iter().any(|item| item.source == image)
            },
            |_, _| None,
        );
        add_mana_v1(
            state,
            actor,
            &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
        );
        activate_v1(state, tar_pit, 0, &[]);
        entry_choosing_v1(state, image, tar_pit, idle_v1);
        let live = state.objects.get(image);
        if (live.zone, live.controller, live.card_def) != (Zone::Battlefield, opponent, tar_pit_def)
        {
            return Err(format!(
                "setup: the opponent's Image is not its Tar Pit: {:?}, {:?}",
                live.zone, live.controller
            ));
        }
        let turn = state.turn;
        run_until_v1(
            state,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        activate_v1(state, wasteland, 0, &[Target::Object(image)]);
        settle_choosing_v1(state, None);
        let live = state.objects.get(image);
        if (live.zone, live.controller) != (Zone::Graveyard, opponent) {
            return Err(format!(
                "setup: the Image did not leave to its owner: {:?}, {:?}",
                live.zone, live.controller
            ));
        }
        Ok(())
    });
    let reanimated = departed.clone().and_then(|game| {
        continued_v1(&game, |state| {
            let reanimate = put(state, actor, "Reanimate", Zone::Hand);
            add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
            cast_v1(state, reanimate, &[Target::Object(image)]);
            entry_choosing_v1(state, image, elves, idle_v1);
            let live = state.objects.get(image);
            if (live.zone, live.controller, live.card_def) != (Zone::Battlefield, actor, elves_def)
            {
                return Err(format!(
                    "setup: the Image is not the actor's Elves: {:?}, {:?}",
                    live.zone, live.controller
                ));
            }
            Ok(())
        })
    });
    (departed, reanimated, image)
}

/// Rulings 1255-1268: the facts of the later-incarnation witness after the
/// reanimation (`r9g_opposing_image_v1`), read from the actual history: the
/// position of the Image's first entry and a summary, or the first fact that
/// differs.
/// - Every move onto the battlefield, in order: Springheart Nantuko from the
///   stack (its bestow), `actor`'s Forest from its hand, the opponent's
///   Image from the stack under the opponent, and the Image from the
///   opponent's graveyard (its `controller_before` the opponent). The
///   Forest is the only land entry of `actor`'s, so no other landfall of
///   the actor's explains anything.
/// - The one paid copy of the Elves, created after the Forest's entry and
///   before the Image's.
/// - The Image's first entry application names Creeping Tar Pit (a land)
///   and its second Llanowar Elves (no land); its departure between, from
///   the battlefield to the graveyard under the opponent.
/// - `actor`'s Reanimate, cast after the departure, with `actor`'s one life
///   loss of the Image's mana value before its move off the stack.
/// - Today the Image is on the battlefield under `actor`, the opponent's,
///   two generations after the one it first entered.
fn r9g_later_facts_v1(
    game: &GameState,
    actor: PlayerId,
    image: ObjectId,
) -> Result<(usize, String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let forest = game
        .objects
        .iter()
        .find(|(_, live)| {
            live.card_def == card("Forest") && live.owner == actor && live.zone == Zone::Battlefield
        })
        .map(|(id, _)| id);
    let (Some(nantuko), Some(forest), Some(reanimate)) = (
        r9g_named_v1(game, "Springheart Nantuko", actor),
        forest,
        r9g_named_v1(game, "Reanimate", actor),
    ) else {
        return Err("the Nantuko, the actor's Forest or Reanimate is missing".into());
    };
    let entries: Vec<(usize, ObjectId, Zone, PlayerId)> = (0..history.len())
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                controller_before,
            }) => Some((at, *object, *from, *controller_before)),
            _ => None,
        })
        .collect();
    let shape: Vec<(ObjectId, Zone, PlayerId)> = entries
        .iter()
        .map(|&(_, object, from, before)| (object, from, before))
        .collect();
    if shape
        != [
            (nantuko, Zone::Stack, actor),
            (forest, Zone::Hand, actor),
            (image, Zone::Stack, opponent),
            (image, Zone::Graveyard, opponent),
        ]
    {
        return Err(format!("the battlefield entries {entries:?}"));
    }
    let (forest_entry, first, second) = (entries[1].0, entries[2].0, entries[3].0);
    let receipts = token_receipts_v1(game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let application = |generation: u32| -> Option<u64> {
        (0..history.len()).find_map(|at| {
            let row = serde_json::to_value(history.get(at)?).ok()?;
            let applied = &row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"];
            if applied["host"]["object"].as_u64() == Some(u64::from(image.0))
                && applied["host"]["zone_change_count"].as_u64() == Some(u64::from(generation))
            {
                applied["values"]["card_def"].as_u64()
            } else {
                None
            }
        })
    };
    let live = game.objects.get(image);
    let later = live.zone_change_count;
    let Some(earlier) = later.checked_sub(2) else {
        return Err(format!("the Image's generation {later}"));
    };
    let moves = r9e_moves_v1(game, image, 0..history.len());
    let departure_ok = matches!(
        moves.as_slice(),
        &[a, d, b] if a == first && b == second && matches!(
            history.get(d),
            Some(CommittedEvent::ZoneChange { from: Zone::Battlefield, to: Zone::Graveyard, controller_before, .. })
                if *controller_before == opponent
        )
    );
    let reanimate_moves = r9e_moves_v1(game, reanimate, second + 1..history.len());
    let losses: Vec<usize> = match reanimate_moves.first() {
        Some(&resolved) => (second + 1..resolved)
            .filter(|&at| {
                matches!(
                    history.get(at),
                    Some(CommittedEvent::LifeLoss { player, amount })
                        if *player == actor && *amount == 2
                )
            })
            .collect(),
        None => Vec::new(),
    };
    if created <= forest_entry
        || created >= first
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || application(earlier) != Some(u64::from(card("Creeping Tar Pit")))
        || application(later) != Some(u64::from(card("Llanowar Elves")))
        || !departure_ok
        || losses.len() != 1
        || (live.zone, live.controller, live.owner) != (Zone::Battlefield, actor, opponent)
    {
        return Err(format!(
            "the paid copy {paid:?} created at {created} (the Forest at {forest_entry}, the \
             Image at {first}); the Image's applications {:?} at {earlier} and {:?} at \
             {later}; its moves {moves:?}; Reanimate's moves {reanimate_moves:?} and the \
             actor's losses {losses:?}; today {:?} under {:?}, owner {:?}",
            application(earlier),
            application(later),
            live.zone,
            live.controller,
            live.owner
        ));
    }
    Ok((
        first,
        format!(
            "Nantuko at {}, the actor's Forest at {forest_entry}, the paid Elves copy {paid:?} \
             created at {created}; the opponent's Image entered from the stack at {first} as \
             Creeping Tar Pit (generation {earlier}), left at {} under the opponent, and \
             returned from its graveyard at {second} as Llanowar Elves (generation {later}) by \
             the actor's Reanimate (life loss at {:?}); today on the battlefield under {:?}, \
             owner {:?}; no other move onto the battlefield",
            entries[0].0, moves[1], losses, live.controller, live.owner
        ),
    ))
}

/// Rulings 1255-1268, the later-incarnation witness
/// (`r9g_opposing_image_v1`): one genuine paid copy of `actor`'s, then the
/// opponent's Image entered from the stack as a copy of Creeping Tar Pit
/// (the opponent's land entry), left, and later returned under `actor` as a
/// copy of the Elves.
/// - Later incarnation facts: the entries, generations, applications,
///   departure, Reanimate and controller change (`r9g_later_facts_v1`), one
///   diagnostic verdict that never stops the test.
/// - Later incarnation 1 and 2: before the reanimation (the Image in the
///   opponent's graveyard), the Metamorph copying the paid copy holds, and
///   an unexplained Green Insect token for the actor is refused: the
///   opponent's land entry funds nothing.
/// - Later incarnation 3 and 4: after the reanimation, the same: holds, and
///   the same unexplained Insect is refused. The Image's present controller
///   belongs to its later incarnation, never to the land entry of the
///   opponent's.
/// - Later incarnation 5 (held): the Image's first entry row rewritten
///   unchanged, after the reanimation.
/// - Later incarnation 6: the game after the reanimation under B21 holds.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9g_eternal_later_incarnation_controller() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (departed, reanimated, image) = r9g_opposing_image_v1(actor);
    let (first, line) = match &reanimated {
        Ok(game) => match r9g_later_facts_v1(game, actor, image) {
            Ok((first, summary)) => (
                Some(first),
                format!("ok later incarnation facts: {summary}"),
            ),
            Err(differs) => (
                None,
                format!("WRONG later incarnation facts: facts differ: {differs}"),
            ),
        },
        Err(reason) => (
            None,
            format!("WRONG later incarnation facts: not reached: {reason}"),
        ),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let paid_copy = |game: GameState| -> Result<GameState, String> {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    };
    let before = departed.and_then(paid_copy);
    let after = reanimated.and_then(paid_copy);
    let unexplained: &dyn Fn(&GameState) -> GameState = &|game: &GameState| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    finished_verdicts_v1(
        &mut wrong,
        "later incarnation 1: the opponent's Image departed, the Metamorph copying the paid copy",
        &before,
        &[(
            "later incarnation 2: an unexplained Green Insect token for the actor",
            unexplained,
        )],
    );
    finished_verdicts_v1(
        &mut wrong,
        "later incarnation 3: the actor reanimated the opponent's Image as Llanowar Elves, the \
         Metamorph copying the paid copy",
        &after,
        &[(
            "later incarnation 4: the same unexplained Green Insect token for the actor",
            unexplained,
        )],
    );
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    r9e_edit_verdicts_v1(
        &mut wrong,
        &after,
        first,
        &[(
            "later incarnation 5: the opponent's Image's first entry row rewritten unchanged",
            unchanged,
            false,
        )],
    );
    finished_b21_verdict_v1(
        &mut wrong,
        "later incarnation 6: after the reanimation, under B21",
        actor,
        &after,
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1269-1280, item 1: Goblin Welder's target roles
/// (`eternal_legacy_e7a_v1` `goblin_welder_effect`: target 0 is the
/// artifact its controller sacrifices, target 1 the artifact card it
/// returns). The Goblin Welder response game of
/// `flat_v9_round9g_eternal_animate_dead_welder_response`
/// (`r9g_welder_response_v1`, played on as for animate dead 2).
/// - Welder slots facts: as there (`r9g_welder_facts_v1`), one diagnostic
///   verdict that never stops the test.
/// - Welder slots 1: the Metamorph copying the paid copy holds.
/// - Welder slots 2 (refused): the Welder's two publication targets
///   exchanged, every move, sacrifice and the Image's history unchanged:
///   Sol Ring is then the sacrifice slot and only Mind Stone, never in a
///   graveyard, is the return slot, so nothing explains Sol Ring's return.
/// - Welder slots 3 (held): the Welder's publication rewritten unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9h_eternal_welder_target_slots() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (settled, image) = r9g_welder_response_v1(actor);
    let next_turn = settled.and_then(|game| r9e_animated_next_turn_v1(&game, actor));
    let (welded, line) = match &next_turn {
        Ok(game) => match r9g_welder_facts_v1(game, actor, image) {
            Ok((_, welded, summary)) => (Some(welded), format!("ok welder slots facts: {summary}")),
            Err(differs) => (
                None,
                format!("WRONG welder slots facts: facts differ: {differs}"),
            ),
        },
        Err(reason) => (
            None,
            format!("WRONG welder slots facts: not reached: {reason}"),
        ),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_turn.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        "welder slots 1: the Welder's exchange resolved while the trigger waited, the Metamorph \
         copying the paid copy on the actor's next turn",
        &finished,
        &[],
    );
    let exchanged: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            let targets = &mut row["CopyProducerAbilityPublishedV1"]["publication"]["targets"];
            let first = targets[0].clone();
            targets[0] = targets[1].clone();
            targets[1] = first;
        })
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        welded,
        &[
            (
                "welder slots 2: the Welder's two publication targets exchanged, Sol Ring in the \
                 sacrifice slot",
                exchanged,
                true,
            ),
            (
                "welder slots 3: the Welder's publication rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1269-1280, item 2: the Animate Dead game of
/// `r9b_animated_image_v1`, played the same way to Animate Dead's cast, with
/// `actor`'s Gurmag Angler in its graveyard from the start and an
/// unregistered response: at the first priority after the Aura's entry, its
/// trigger waiting and the opponent's Image still in its graveyard, `actor`
/// casts Necromancy (as though it had flash, so it is sacrificed at the next
/// cleanup). It enters from the stack, and its own entry trigger, which
/// writes no copy-producer publication, targets the Angler and returns it
/// under `actor`. The Animate Dead trigger then returns the Image as a copy
/// of Creeping Tar Pit, Animate Dead's leave trigger sacrifices it and
/// `actor` pays for the copy of the Elves, as before, and play settles.
/// Returns that game, or why there is none (a setup panic, a halt, or an
/// unasked target or copy choice), the Image and the Angler.
fn r9h_necromancy_response_v1(actor: PlayerId) -> (Result<GameState, String>, [ObjectId; 2]) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Graveyard);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let angler = put(&mut state, actor, "Gurmag Angler", Zone::Graveyard);
    let settled = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        add_mana_v1(
            state,
            actor,
            &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
        );
        activate_v1(state, tar_pit, 0, &[]);
        settle_choosing_v1(state, None);
        let animate = put(state, actor, "Animate Dead", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        cast_v1(state, animate, &[Target::Object(image)]);
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && state.stack.iter().any(|item| {
                        item.source == animate
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
                    && state.objects.get(image).zone == Zone::Graveyard
            },
            |_, _| None,
        );
        let necromancy = put(state, actor, "Necromancy", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        cast_v1(state, necromancy, &[]);
        let aimed = std::cell::Cell::new(false);
        let chose = std::cell::Cell::new(false);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && state.stack.iter().any(|item| item.source == nantuko)
            },
            |state, decision| match decision {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } if *spell == necromancy && legal_targets.contains(&Target::Object(angler)) => {
                    aimed.set(true);
                    Some(Action::ChooseTarget(Target::Object(angler)))
                }
                Decision::ChooseEffectOption { source, .. } if *source == image => {
                    let (_, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state)?;
                    let index = candidates
                        .iter()
                        .position(|&candidate| candidate == tar_pit)?;
                    chose.set(true);
                    Some(Action::ChooseEffectOption(
                        u16::try_from(index + 1).unwrap(),
                    ))
                }
                _ => None,
            },
        );
        if !aimed.get() || !chose.get() {
            return Err(format!(
                "setup: Necromancy aimed at the Angler {}, the Image chose Tar Pit {}",
                aimed.get(),
                chose.get()
            ));
        }
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, [image, angler])
}

/// Rulings 1269-1280: the facts of the Necromancy response game
/// (`r9h_necromancy_response_v1`, played on as for animate dead 2, through
/// the actor's cleanup), read from the actual history: the positions of
/// Necromancy's published cast and of its entry, and a summary, or the
/// first fact that differs.
/// - The Image's one entry, from the opponent's graveyard with its
///   `controller_before` the opponent, unmoved since Animate Dead's cast;
///   one Aura incarnation through it and the trigger's one publication,
///   bound to the Aura's entry by `actor`.
/// - Necromancy's one cast by `actor` after that publication, its bare cast
///   right after, and its first move, from the stack to the battlefield; the
///   Angler's one return from its graveyard after that entry and before the
///   Image's, unmoved from Necromancy's cast to it; Necromancy's next move
///   after the Image's entry, as is the Angler's (the cleanup sacrifice).
/// - From the trigger's publication to the Image's entry: no cast but
///   Necromancy's, no copy-producer publication, no graveyard return but
///   the Angler's and no step boundary.
/// - The Image's sacrifice by `actor` and its one move after the entry,
///   under `actor`; one paid copy of the Elves created after the entry;
///   today the Image is in the graveyard, its owner's, under its owner.
fn r9h_necromancy_facts_v1(
    game: &GameState,
    actor: PlayerId,
    image: ObjectId,
    angler: ObjectId,
) -> Result<(usize, usize, String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let casts_of = |printing: u16| -> Vec<(usize, crate::cast_identity_v1::ReceiptV1)> {
        (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if game.objects.get(receipt.spell).card_def == printing =>
                {
                    Some((at, *receipt))
                }
                _ => None,
            })
            .collect()
    };
    let entries = battlefield_entries_v1(game, image);
    let &[entry] = entries.as_slice() else {
        return Err(format!("the Image's battlefield entries {entries:?}"));
    };
    if !matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
            if *controller_before == opponent
    ) {
        return Err(format!(
            "the Image's entry at {entry}: {:?}",
            history.get(entry)
        ));
    }
    let animate_casts = casts_of(card("Animate Dead"));
    let necromancy_casts = casts_of(card("Necromancy"));
    let (&[(animate_at, animate)], &[(necromancy_at, necromancy)]) =
        (animate_casts.as_slice(), necromancy_casts.as_slice())
    else {
        return Err(format!(
            "the published casts of Animate Dead {animate_casts:?} and Necromancy \
             {necromancy_casts:?}"
        ));
    };
    let aura_moves = r9e_moves_v1(game, animate.spell, animate_at..history.len());
    let (Some(&aura_entry), Some(&aura_left)) = (aura_moves.first(), aura_moves.get(1)) else {
        return Err(format!("the Aura's moves {aura_moves:?}"));
    };
    let published_list: Vec<usize> = (aura_entry + 1..entry)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                    if publication.source.source == animate.spell
                        && publication.evidence_at == aura_entry
                        && publication.source.controller == actor
            )
        })
        .collect();
    let &[published] = published_list.as_slice() else {
        return Err(format!(
            "the Aura's trigger publications {published_list:?}"
        ));
    };
    let necromancy_moves = r9e_moves_v1(game, necromancy.spell, necromancy_at..history.len());
    let angler_moves = r9e_moves_v1(game, angler, necromancy_at..history.len());
    let (&[necromancy_entry, necromancy_left], &[returned, angler_left]) =
        (necromancy_moves.as_slice(), angler_moves.as_slice())
    else {
        return Err(format!(
            "Necromancy's moves {necromancy_moves:?} and the Angler's {angler_moves:?}"
        ));
    };
    let find = |test: &dyn Fn(&CommittedEvent) -> bool| -> Vec<usize> {
        (published + 1..entry)
            .filter(|&at| history.get(at).is_some_and(test))
            .collect()
    };
    let casts = find(&|event| {
        matches!(
            event,
            CommittedEvent::PublishedCastIdentityV1 { .. } | CommittedEvent::SpellCast { .. }
        )
    });
    let publications =
        find(&|event| matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { .. }));
    let returns = find(&|event| {
        matches!(
            event,
            CommittedEvent::ZoneChange {
                from: Zone::Graveyard,
                to: Zone::Battlefield,
                ..
            }
        )
    });
    let boundaries = find(&crate::copy_entry_v1::is_step_boundary);
    if animate.controller != actor
        || necromancy.controller != actor
        || !r9e_moves_v1(game, image, animate_at..entry).is_empty()
        || aura_entry >= entry
        || aura_left <= entry
        || necromancy_at <= published
        || casts != [necromancy_at, necromancy_at + 1]
        || !matches!(
            history.get(necromancy_entry),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Stack,
                to: Zone::Battlefield,
                ..
            })
        )
        || necromancy_entry >= returned
        || returned >= entry
        || !matches!(
            history.get(returned),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Graveyard,
                to: Zone::Battlefield,
                ..
            })
        )
        || necromancy_left <= entry
        || angler_left <= entry
        || !publications.is_empty()
        || returns != [returned]
        || !boundaries.is_empty()
    {
        return Err(format!(
            "Animate Dead cast at {animate_at}, the Aura's moves {aura_moves:?}, the trigger \
             published at {published}; Necromancy cast at {necromancy_at} by {:?}, its moves \
             {necromancy_moves:?}; the Angler's moves {angler_moves:?}; casts {casts:?}, \
             publications {publications:?}, returns {returns:?}, step boundaries {boundaries:?} \
             before the Image's entry at {entry}",
            necromancy.controller
        ));
    }
    let after = r9e_moves_v1(game, image, entry + 1..history.len());
    let &[left] = after.as_slice() else {
        return Err(format!("the Image's moves after its entry {after:?}"));
    };
    let sacrificed: Vec<usize> = (entry + 1..left)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::Sacrificed { object, controller_before, .. })
                    if *object == image && *controller_before == actor
            )
        })
        .collect();
    let receipts = token_receipts_v1(game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let live = game.objects.get(image);
    if sacrificed.len() != 1
        || !matches!(
            history.get(left),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                controller_before,
                ..
            }) if *controller_before == actor
        )
        || created <= entry
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || live.zone != Zone::Graveyard
        || live.controller != opponent
        || live.owner != opponent
    {
        return Err(format!(
            "the Image's sacrifices {sacrificed:?} and departure at {left}: {:?}; the paid copy \
             {paid:?} created at {created}; today {:?} under {:?}, owner {:?}",
            history.get(left),
            live.zone,
            live.controller,
            live.owner
        ));
    }
    let names: Vec<String> = (published + 1..entry)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    Ok((
        necromancy_at,
        necromancy_entry,
        format!(
            "Animate Dead cast at {animate_at}, the Aura's entry at {aura_entry}, its trigger \
             published at {published}; Necromancy cast at {necromancy_at} by the actor, onto \
             the battlefield at {necromancy_entry}; the Angler returned at {returned}; rows \
             from the trigger's publication to the Image's entry at {entry} {names:?}; the \
             Aura's next move at {aura_left}; Necromancy left at {necromancy_left} and the \
             Angler at {angler_left}; the Image sacrificed at {sacrificed:?} and to the \
             graveyard at {left} under the actor; the paid Elves copy {paid:?} created at \
             {created}; today the Image in the graveyard at generation {} under {:?}, owner {:?}",
            live.zone_change_count, live.controller, live.owner
        ),
    ))
}

/// Rulings 1269-1280, item 2: Animate Dead's trigger with an unregistered
/// completed response (`r9h_necromancy_response_v1`: the actor's
/// Necromancy, cast while the trigger waits, enters and its entry trigger
/// returns the actor's Gurmag Angler), played on as for animate dead 2
/// (`r9e_animated_next_turn_v1`, through the actor's cleanup, which
/// sacrifices Necromancy and the Angler).
/// - Necromancy response facts: the actual history's order, the response's
///   cast, entry and return, the trigger, the Aura, the Image, the
///   sacrifices, the cleanup and one paid outcome
///   (`r9h_necromancy_facts_v1`), one diagnostic verdict that never stops
///   the test.
/// - Necromancy response 1: the Metamorph copying the paid copy holds: the
///   Angler's return is Necromancy's own (its printing, its entry from the
///   stack and that incarnation still there, the Angler unmoved in its
///   graveyard since), so the later Image return is the trigger's.
/// - Necromancy response 2 (refused): Necromancy's published printing
///   rewritten as Dark Ritual, a contradicting producer with no entry
///   trigger: nothing explains the Angler's return.
/// - Necromancy response 3 (refused): Necromancy's entry row replaced by an
///   unrelated row: the response never leaves the stack.
/// - Necromancy response 4 (refused): an unexplained Green Insect token for
///   the actor.
/// - Necromancy response 5 (held): Necromancy's entry row rewritten
///   unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9h_eternal_animate_dead_necromancy_response() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let insect_def = card(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN);
    let ritual_def = card("Dark Ritual");
    let (settled, [image, angler]) = r9h_necromancy_response_v1(actor);
    let next_turn = settled.and_then(|game| r9e_animated_next_turn_v1(&game, actor));
    let (evidence, line) = match &next_turn {
        Ok(game) => match r9h_necromancy_facts_v1(game, actor, image, angler) {
            Ok((cast_at, entered, summary)) => (
                Some((cast_at, entered)),
                format!("ok necromancy response facts: {summary}"),
            ),
            Err(differs) => (
                None,
                format!("WRONG necromancy response facts: facts differ: {differs}"),
            ),
        },
        Err(reason) => (
            None,
            format!("WRONG necromancy response facts: not reached: {reason}"),
        ),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_turn.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        "necromancy response 1: Necromancy returned the Angler while the trigger waited, the \
         Image sacrificed naturally and the opponent played a Forest, the Metamorph copying the \
         paid copy on the actor's next turn",
        &finished,
        &[],
    );
    let as_ritual: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["PublishedCastIdentityV1"]["receipt"]["public_identity"]["Known"]["card_def"] =
                ritual_def.into();
        })
    };
    let missing: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let cast_at = evidence.map(|(cast_at, _)| cast_at);
    let entered = evidence.map(|(_, entered)| entered);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        cast_at,
        &[(
            "necromancy response 2: Necromancy's published printing rewritten as Dark Ritual",
            as_ritual,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        entered,
        &[
            (
                "necromancy response 3: Necromancy's entry row replaced by an unrelated row",
                missing,
                true,
            ),
            (
                "necromancy response 4: an unexplained Green Insect token for the actor",
                unexplained,
                true,
            ),
            (
                "necromancy response 5: Necromancy's entry row rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1281-1293: how Necromancy's entry trigger, aimed at the actor's
/// Gurmag Angler, comes to do nothing at the second priority it gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R9iLossV1 {
    /// Lost target: the actor's Tormod's Crypt exiles the actor's
    /// graveyard, the Angler with it.
    Target,
    /// Lost source: the actor's Disenchant destroys Necromancy.
    Source,
}

/// Rulings 1281-1293: the Necromancy response game of
/// `r9h_necromancy_response_v1` (the actor's Tormod's Crypt also on the
/// battlefield from the start), played the same way until Necromancy's
/// entry trigger is aimed at the actor's Angler with the opponent's Image
/// still in its graveyard; at the priority that follows, with that trigger
/// and Animate Dead's both waiting, `loss` takes place by actual actions, so
/// Necromancy's trigger does nothing. Animate Dead's trigger then returns
/// the Image as a copy of Creeping Tar Pit, Animate Dead's leave trigger
/// sacrifices it and the actor pays for the copy of the Elves, and play
/// settles. Returns that game, or why there is none, and the Image, the
/// Angler and Necromancy.
fn r9i_necromancy_loss_v1(
    actor: PlayerId,
    loss: R9iLossV1,
) -> (Result<GameState, String>, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Graveyard);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let angler = put(&mut state, actor, "Gurmag Angler", Zone::Graveyard);
    let crypt = put(&mut state, actor, "Tormod's Crypt", Zone::Battlefield);
    let necromancy = put(&mut state, actor, "Necromancy", Zone::Hand);
    let settled = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        add_mana_v1(
            state,
            actor,
            &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
        );
        activate_v1(state, tar_pit, 0, &[]);
        settle_choosing_v1(state, None);
        let animate = put(state, actor, "Animate Dead", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        cast_v1(state, animate, &[Target::Object(image)]);
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        let waiting = |state: &GameState, source: ObjectId| {
            state.stack.iter().any(|item| {
                item.source == source && item.kind == crate::state::StackItemKind::TriggeredAbility
            })
        };
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && waiting(state, animate)
                    && state.objects.get(image).zone == Zone::Graveyard
            },
            |_, _| None,
        );
        add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        cast_v1(state, necromancy, &[]);
        let aimed = std::cell::Cell::new(false);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && waiting(state, necromancy)
                    && waiting(state, animate)
            },
            |_, decision| match decision {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } if *spell == necromancy && legal_targets.contains(&Target::Object(angler)) => {
                    aimed.set(true);
                    Some(Action::ChooseTarget(Target::Object(angler)))
                }
                _ => None,
            },
        );
        if !aimed.get() || state.objects.get(image).zone != Zone::Graveyard {
            return Err(format!(
                "setup: Necromancy's trigger aimed at the Angler {}, the Image {:?}",
                aimed.get(),
                state.objects.get(image).zone
            ));
        }
        match loss {
            R9iLossV1::Target => activate_v1(state, crypt, 0, &[Target::Player(actor)]),
            R9iLossV1::Source => {
                let disenchant = put(state, actor, "Disenchant", Zone::Hand);
                add_mana_v1(state, actor, &[(ManaColor::W, 1), (ManaColor::C, 1)]);
                cast_v1(state, disenchant, &[Target::Object(necromancy)]);
            }
        }
        entry_choosing_v1(state, image, tar_pit, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.iter().any(|item| item.source == nantuko)
        });
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, [image, angler, necromancy])
}

/// Rulings 1281-1293: the facts of a lost-Necromancy game
/// (`r9i_necromancy_loss_v1`, played on as for animate dead 2), read from
/// the actual history: the positions of Animate Dead's trigger publication
/// and of the loss's own row (the Angler's exile, or Necromancy's
/// destruction), and a summary, or the first fact that differs.
/// - The Image's one entry, from the opponent's graveyard with its
///   `controller_before` the opponent, unmoved since Animate Dead's cast;
///   one Aura incarnation through it and the trigger's one publication,
///   bound to the Aura's entry by `actor`.
/// - Necromancy's one cast by `actor` after that publication and its first
///   move, from the stack to the battlefield, before the Image's entry; the
///   Angler never on the battlefield.
/// - Lost target: the Angler's one move after Necromancy's entry, from the
///   graveyard to exile, before the Image's entry; Necromancy's next move
///   after the Image's entry (it is there at the return). Lost source:
///   Necromancy's next move, from the battlefield to the graveyard, before
///   the Image's entry, after Disenchant's one cast by `actor`, whose move
///   off the stack also precedes it; the Angler unmoved since.
/// - From the trigger's publication to the Image's entry: no cast but those,
///   no copy-producer publication, no graveyard return and no step
///   boundary.
/// - The Image's sacrifice by `actor` and its one move after the entry,
///   under `actor`; one paid copy of the Elves created after the entry;
///   today the Image is in the graveyard, its owner's, under its owner.
fn r9i_loss_facts_v1(
    game: &GameState,
    actor: PlayerId,
    [image, angler, necromancy]: [ObjectId; 3],
    loss: R9iLossV1,
) -> Result<(usize, usize, String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let casts_of = |printing: u16| -> Vec<(usize, crate::cast_identity_v1::ReceiptV1)> {
        (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if game.objects.get(receipt.spell).card_def == printing =>
                {
                    Some((at, *receipt))
                }
                _ => None,
            })
            .collect()
    };
    let moved = |object: ObjectId, at: usize, from: Zone, to: Zone| {
        matches!(
            history.get(at),
            Some(CommittedEvent::ZoneChange { object: changed, from: was, to: is, .. })
                if *changed == object && *was == from && *is == to
        )
    };
    let entries = battlefield_entries_v1(game, image);
    let &[entry] = entries.as_slice() else {
        return Err(format!("the Image's battlefield entries {entries:?}"));
    };
    if !matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
            if *controller_before == opponent
    ) {
        return Err(format!(
            "the Image's entry at {entry}: {:?}",
            history.get(entry)
        ));
    }
    let animate_casts = casts_of(card("Animate Dead"));
    let necromancy_casts = casts_of(card("Necromancy"));
    let (&[(animate_at, animate)], &[(necromancy_at, cast)]) =
        (animate_casts.as_slice(), necromancy_casts.as_slice())
    else {
        return Err(format!(
            "the published casts of Animate Dead {animate_casts:?} and Necromancy \
             {necromancy_casts:?}"
        ));
    };
    let aura_moves = r9e_moves_v1(game, animate.spell, animate_at..history.len());
    let (Some(&aura_entry), Some(&aura_left)) = (aura_moves.first(), aura_moves.get(1)) else {
        return Err(format!("the Aura's moves {aura_moves:?}"));
    };
    let published_list: Vec<usize> = (aura_entry + 1..entry)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                    if publication.source.source == animate.spell
                        && publication.evidence_at == aura_entry
                        && publication.source.controller == actor
            )
        })
        .collect();
    let &[published] = published_list.as_slice() else {
        return Err(format!(
            "the Aura's trigger publications {published_list:?}"
        ));
    };
    let necromancy_moves = r9e_moves_v1(game, necromancy, necromancy_at..history.len());
    let angler_moves = r9e_moves_v1(game, angler, necromancy_at..history.len());
    let (Some(&necromancy_entry), Some(&necromancy_left)) =
        (necromancy_moves.first(), necromancy_moves.get(1))
    else {
        return Err(format!("Necromancy's moves {necromancy_moves:?}"));
    };
    let mut casts_expected = vec![necromancy_at, necromancy_at + 1];
    let (evidence, route) = match loss {
        R9iLossV1::Target => {
            let &[lost] = angler_moves.as_slice() else {
                return Err(format!("the Angler's moves {angler_moves:?}"));
            };
            if lost <= necromancy_entry
                || lost >= entry
                || necromancy_left <= entry
                || !moved(angler, lost, Zone::Graveyard, Zone::Exile)
            {
                return Err(format!(
                    "the Angler exiled at {lost}, Necromancy's moves {necromancy_moves:?}, the \
                     Image's entry at {entry}"
                ));
            }
            (
                lost,
                format!(
                    "the Angler exiled from the graveyard at {lost}; Necromancy still on the \
                     battlefield, its next move at {necromancy_left}"
                ),
            )
        }
        R9iLossV1::Source => {
            let disenchant_casts = casts_of(card("Disenchant"));
            let &[(disenchant_at, disenchant)] = disenchant_casts.as_slice() else {
                return Err(format!("Disenchant's casts {disenchant_casts:?}"));
            };
            let disenchant_moves =
                r9e_moves_v1(game, disenchant.spell, disenchant_at..history.len());
            if !angler_moves.is_empty()
                || disenchant.controller != actor
                || disenchant_at <= necromancy_entry
                || necromancy_left >= entry
                || !moved(
                    necromancy,
                    necromancy_left,
                    Zone::Battlefield,
                    Zone::Graveyard,
                )
                || !matches!(disenchant_moves.first(), Some(&at) if at < entry
                    && moved(disenchant.spell, at, Zone::Stack, Zone::Graveyard))
            {
                return Err(format!(
                    "Disenchant cast at {disenchant_at}, its moves {disenchant_moves:?}; \
                     Necromancy's moves {necromancy_moves:?}; the Angler's moves \
                     {angler_moves:?}; the Image's entry at {entry}"
                ));
            }
            casts_expected.extend([disenchant_at, disenchant_at + 1]);
            (
                necromancy_left,
                format!(
                    "Disenchant cast at {disenchant_at}; Necromancy destroyed at \
                     {necromancy_left}; the Angler unmoved"
                ),
            )
        }
    };
    let find = |test: &dyn Fn(&CommittedEvent) -> bool| -> Vec<usize> {
        (published + 1..entry)
            .filter(|&at| history.get(at).is_some_and(test))
            .collect()
    };
    let casts = find(&|event| {
        matches!(
            event,
            CommittedEvent::PublishedCastIdentityV1 { .. } | CommittedEvent::SpellCast { .. }
        )
    });
    let publications =
        find(&|event| matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { .. }));
    let returns = find(&|event| {
        matches!(
            event,
            CommittedEvent::ZoneChange {
                from: Zone::Graveyard,
                to: Zone::Battlefield,
                ..
            }
        )
    });
    let boundaries = find(&crate::copy_entry_v1::is_step_boundary);
    if animate.controller != actor
        || cast.controller != actor
        || !r9e_moves_v1(game, image, animate_at..entry).is_empty()
        || aura_entry >= entry
        || aura_left <= entry
        || necromancy_at <= published
        || necromancy_entry >= entry
        || !moved(necromancy, necromancy_entry, Zone::Stack, Zone::Battlefield)
        || !battlefield_entries_v1(game, angler).is_empty()
        || casts != casts_expected
        || !publications.is_empty()
        || !returns.is_empty()
        || !boundaries.is_empty()
    {
        return Err(format!(
            "Animate Dead cast at {animate_at}, the Aura's moves {aura_moves:?}, the trigger \
             published at {published}; Necromancy cast at {necromancy_at}, its moves \
             {necromancy_moves:?}; casts {casts:?} (expected {casts_expected:?}), publications \
             {publications:?}, returns {returns:?}, step boundaries {boundaries:?} before the \
             Image's entry at {entry}"
        ));
    }
    let after = r9e_moves_v1(game, image, entry + 1..history.len());
    let &[left] = after.as_slice() else {
        return Err(format!("the Image's moves after its entry {after:?}"));
    };
    let sacrificed: Vec<usize> = (entry + 1..left)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::Sacrificed { object, controller_before, .. })
                    if *object == image && *controller_before == actor
            )
        })
        .collect();
    let receipts = token_receipts_v1(game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let live = game.objects.get(image);
    if sacrificed.len() != 1
        || !moved(image, left, Zone::Battlefield, Zone::Graveyard)
        || !matches!(
            history.get(left),
            Some(CommittedEvent::ZoneChange { controller_before, .. }) if *controller_before == actor
        )
        || created <= entry
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || live.zone != Zone::Graveyard
        || live.controller != opponent
        || live.owner != opponent
    {
        return Err(format!(
            "the Image's sacrifices {sacrificed:?} and departure at {left}: {:?}; the paid copy \
             {paid:?} created at {created}; today {:?} under {:?}, owner {:?}",
            history.get(left),
            live.zone,
            live.controller,
            live.owner
        ));
    }
    let names: Vec<String> = (published + 1..entry)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    Ok((
        published,
        evidence,
        format!(
            "Animate Dead cast at {animate_at}, the Aura's entry at {aura_entry}, its trigger \
             published at {published}; Necromancy cast at {necromancy_at}, onto the battlefield \
             at {necromancy_entry}; {route}; rows from the trigger's publication to the Image's \
             entry at {entry} {names:?}; the Aura's next move at {aura_left}; the Image \
             sacrificed at {sacrificed:?} and to the graveyard at {left} under the actor; the \
             paid Elves copy {paid:?} created at {created}; today the Image in the graveyard at \
             generation {} under {:?}, owner {:?}",
            live.zone_change_count, live.controller, live.owner
        ),
    ))
}

/// Rulings 1281-1293: the verdicts of one lost-Necromancy route (`loss`),
/// labelled `name`, played on as for animate dead 2
/// (`r9e_animated_next_turn_v1`, through the actor's cleanup).
/// - Facts: `r9i_loss_facts_v1`, one diagnostic verdict that never stops
///   the test.
/// - 1: the Metamorph copying the paid copy holds: Necromancy's trigger,
///   its target or its source lost, made no return, and Animate Dead's
///   trigger returned the Image under the actor's control.
/// - 2 and 3 (refused): Animate Dead's trigger publication under the
///   opponent's control (contradicting), or replaced by an unrelated row
///   (missing).
/// - 4: the loss's own row replaced by an unrelated row. Lost target
///   (held): Necromancy's unrecorded target could then have been the Image,
///   returned under the same controller, which contradicts nothing. Lost
///   source (refused): Necromancy's recorded moves then contradict the
///   live card in the graveyard.
/// - 5 (refused): an unexplained Green Insect token for the actor.
/// - 6 (held): the loss's own row rewritten unchanged.
fn r9i_loss_verdicts_v1(loss: R9iLossV1, name: &str, what: &str, evidence: &str) {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (settled, objects) = r9i_necromancy_loss_v1(actor, loss);
    let next_turn = settled.and_then(|game| r9e_animated_next_turn_v1(&game, actor));
    let (positions, line) = match &next_turn {
        Ok(game) => match r9i_loss_facts_v1(game, actor, objects, loss) {
            Ok((published, row, summary)) => (
                Some((published, row)),
                format!("ok {name} facts: {summary}"),
            ),
            Err(differs) => (None, format!("WRONG {name} facts: facts differ: {differs}")),
        },
        Err(reason) => (None, format!("WRONG {name} facts: not reached: {reason}")),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_turn.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        &format!(
            "{name} 1: {what}, the Image sacrificed naturally and the opponent played a Forest, \
             the Metamorph copying the paid copy on the actor's next turn"
        ),
        &finished,
        &[],
    );
    let opposing: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["CopyProducerAbilityPublishedV1"]["publication"]["source"]["controller"] =
                serde_json::to_value(opponent).unwrap();
        })
    };
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let labels = [
        format!("{name} 2: Animate Dead's trigger publication under the opponent's control"),
        format!("{name} 3: Animate Dead's trigger publication replaced by an unrelated row"),
        format!("{name} 4: {evidence} replaced by an unrelated row"),
        format!("{name} 5: an unexplained Green Insect token for the actor"),
        format!("{name} 6: {evidence} rewritten unchanged"),
    ];
    let published = positions.map(|(published, _)| published);
    let row = positions.map(|(_, row)| row);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        published,
        &[
            (labels[0].as_str(), opposing, true),
            (labels[1].as_str(), unrelated, true),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        row,
        &[
            (labels[2].as_str(), unrelated, loss == R9iLossV1::Source),
            (labels[3].as_str(), unexplained, true),
            (labels[4].as_str(), unchanged, false),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1281-1293, lost target: Tormod's Crypt exiles the actor's
/// graveyard while Necromancy's trigger, aimed at the actor's Gurmag
/// Angler, and Animate Dead's both wait (`r9i_loss_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9i_eternal_necromancy_lost_target() {
    r9i_loss_verdicts_v1(
        R9iLossV1::Target,
        "necromancy lost target",
        "Tormod's Crypt exiled the Angler before Necromancy's trigger resolved",
        "the Angler's exile",
    );
}

/// Rulings 1281-1293, lost source: Disenchant destroys Necromancy while its
/// trigger, aimed at the actor's Gurmag Angler, and Animate Dead's both
/// wait (`r9i_loss_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9i_eternal_necromancy_lost_source() {
    r9i_loss_verdicts_v1(
        R9iLossV1::Source,
        "necromancy lost source",
        "Disenchant destroyed Necromancy before its trigger resolved",
        "Necromancy's destruction",
    );
}

/// Rulings 1340-1351: the actor's answer to the opponent's Necromancy
/// trigger, aimed at the actor's Gurmag Angler, at the actor's priority
/// with that trigger and Animate Dead's both waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R9jAnswerV1 {
    /// Stifle counters Necromancy's trigger, targeted by its stack identity.
    Stifle,
    /// Round 13f. The creature's entry trigger counters Necromancy's.
    Tidebinder,
    /// Tormod's Crypt exiles the actor's graveyard, the Angler with it.
    Crypt,
    /// Disenchant destroys Necromancy.
    Disenchant,
}

/// Rulings 1340-1351: the Animate Dead game of `r9b_animated_image_v1`
/// (the actor's Gurmag Angler in its graveyard and Tormod's Crypt on its
/// battlefield from the start), played the same way to Animate Dead's cast.
/// At the first priority the opponent gets with Animate Dead's trigger
/// waiting and the Image still in its graveyard, the opponent casts
/// Necromancy (as though it had flash, so it is sacrificed at the next
/// cleanup); it enters and its entry trigger is aimed at the actor's Angler.
/// At the actor's priority with both triggers waiting, `answer` takes place
/// by actual actions. Animate Dead's trigger then returns the Image as a
/// copy of Creeping Tar Pit, Animate Dead's leave trigger sacrifices it and
/// the actor pays for the copy of the Elves, and play settles. Returns that
/// game, or why there is none, and the Image, the Angler and Necromancy.
fn r9j_opposing_necromancy_v1(
    actor: PlayerId,
    answer: R9jAnswerV1,
) -> (Result<GameState, String>, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Graveyard);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let angler = put(&mut state, actor, "Gurmag Angler", Zone::Graveyard);
    let crypt = put(&mut state, actor, "Tormod's Crypt", Zone::Battlefield);
    let necromancy = put(&mut state, opponent, "Necromancy", Zone::Hand);
    let settled = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        add_mana_v1(
            state,
            actor,
            &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
        );
        activate_v1(state, tar_pit, 0, &[]);
        settle_choosing_v1(state, None);
        let animate = put(state, actor, "Animate Dead", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        cast_v1(state, animate, &[Target::Object(image)]);
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        let waiting = |state: &GameState, source: ObjectId| {
            state.stack.iter().any(|item| {
                item.source == source && item.kind == crate::state::StackItemKind::TriggeredAbility
            })
        };
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == opponent)
                    && waiting(state, animate)
                    && state.objects.get(image).zone == Zone::Graveyard
            },
            |_, _| None,
        );
        add_mana_v1(state, opponent, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        cast_v1(state, necromancy, &[]);
        let aimed = std::cell::Cell::new(false);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && waiting(state, necromancy)
                    && waiting(state, animate)
            },
            |_, decision| match decision {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } if *spell == necromancy && legal_targets.contains(&Target::Object(angler)) => {
                    aimed.set(true);
                    Some(Action::ChooseTarget(Target::Object(angler)))
                }
                _ => None,
            },
        );
        if !aimed.get() || state.objects.get(image).zone != Zone::Graveyard {
            return Err(format!(
                "setup: the opponent's Necromancy trigger aimed at the Angler {}, the Image {:?}",
                aimed.get(),
                state.objects.get(image).zone
            ));
        }
        match answer {
            R9jAnswerV1::Stifle => {
                let Some(trigger) = state
                    .stack
                    .iter()
                    .find(|item| {
                        item.source == necromancy
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
                    .map(|item| item.v4.stack_item_id)
                else {
                    return Err("setup: no waiting Necromancy trigger".into());
                };
                let stifle = put(state, actor, "Stifle", Zone::Hand);
                add_mana_v1(state, actor, &[(ManaColor::U, 1)]);
                cast_stifle_v1(state, stifle, trigger);
                if !state.stack.iter().any(|item| {
                    item.source == stifle && item.targets == [Target::StackItem(trigger)]
                }) {
                    return Err("setup: Stifle does not target Necromancy's trigger".into());
                }
            }
            R9jAnswerV1::Tidebinder => {
                let trigger = state
                    .stack
                    .iter()
                    .find(|item| {
                        item.source == necromancy
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
                    .expect("the opposing Necromancy trigger")
                    .v4
                    .stack_item_id;
                let target = Target::StackItem(trigger);
                let tidebinder = put(state, actor, "Tishana's Tidebinder", Zone::Hand);
                add_mana_v1(state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
                cast_v1(state, tidebinder, &[]);
                run_until_v1(
                    state,
                    |state, decision| {
                        matches!(decision, Decision::CastSpellOrPass { .. })
                            && waiting(state, tidebinder)
                    },
                    |_, decision| match decision {
                        Decision::ChooseTargets {
                            spell,
                            legal_targets,
                            ..
                        } if *spell == tidebinder && legal_targets.contains(&target) => {
                            Some(Action::ChooseTarget(target))
                        }
                        Decision::ChooseTargets {
                            spell,
                            can_finish: true,
                            ..
                        } if *spell == tidebinder => Some(Action::FinishEffectSelection),
                        _ => None,
                    },
                );
                assert!(waiting(state, animate) && waiting(state, necromancy));
                assert!(state
                    .stack
                    .last()
                    .is_some_and(|item| { item.source == tidebinder && item.targets == [target] }));
                run_until_v1(
                    state,
                    |state, decision| {
                        matches!(decision, Decision::CastSpellOrPass { .. })
                            && !waiting(state, tidebinder)
                    },
                    |_, _| None,
                );
                assert!(waiting(state, animate) && !waiting(state, necromancy));
                assert_eq!(state.objects.get(angler).zone, Zone::Graveyard);
                assert_eq!(state.objects.get(necromancy).zone, Zone::Battlefield);
            }
            R9jAnswerV1::Crypt => activate_v1(state, crypt, 0, &[Target::Player(actor)]),
            R9jAnswerV1::Disenchant => {
                let disenchant = put(state, actor, "Disenchant", Zone::Hand);
                add_mana_v1(state, actor, &[(ManaColor::W, 1), (ManaColor::C, 1)]);
                cast_v1(state, disenchant, &[Target::Object(necromancy)]);
            }
        }
        entry_choosing_v1(state, image, tar_pit, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.iter().any(|item| item.source == nantuko)
        });
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, [image, angler, necromancy])
}

/// Rulings 1340-1351: the facts of an opposing-Necromancy game
/// (`r9j_opposing_necromancy_v1`, played on as for animate dead 2, through
/// the actor's cleanup), read from the actual history: the positions of
/// Animate Dead's trigger publication, of Necromancy's entry and of the
/// answer's own first and last rows (Stifle's published cast and its move
/// off the stack, the Angler's exile, or Necromancy's destruction), and a
/// summary, or the first fact that differs.
/// - The Image's one entry, from the opponent's graveyard with its
///   `controller_before` the opponent, unmoved since Animate Dead's cast;
///   one Aura incarnation through it and the trigger's one publication,
///   bound to the Aura's entry by `actor`.
/// - Necromancy's one cast by the opponent after that publication, its
///   first move from the stack to the battlefield before the Image's entry,
///   and its next move under the opponent; the Angler never on the
///   battlefield.
/// - Stifle: its one cast by `actor` after Necromancy's entry and its move
///   from the stack to the graveyard before the Image's entry; Necromancy's
///   next move after the Image's entry; the Angler unmoved since
///   Necromancy's cast. Crypt: the Angler's one move, from the graveyard to
///   exile, between Necromancy's entry and the Image's; Necromancy's next
///   move after the Image's entry. Disenchant: its one cast by `actor` after
///   Necromancy's entry and its move off the stack, and Necromancy's next
///   move, from the battlefield to the graveyard, before the Image's entry;
///   the Angler unmoved.
/// - From the trigger's publication to the Image's entry: no cast but
///   those, no copy-producer publication, no graveyard return and no step
///   boundary.
/// - The Image's sacrifice by `actor` and its one move after the entry,
///   under `actor`; one paid copy of the Elves created after the entry;
///   today the Image is in the graveyard, its owner's, under its owner.
fn r9j_opposing_facts_v1(
    game: &GameState,
    actor: PlayerId,
    [image, angler, necromancy]: [ObjectId; 3],
    answer: R9jAnswerV1,
) -> Result<([usize; 4], String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let casts_of = |printing: u16| -> Vec<(usize, crate::cast_identity_v1::ReceiptV1)> {
        (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if game.objects.get(receipt.spell).card_def == printing =>
                {
                    Some((at, *receipt))
                }
                _ => None,
            })
            .collect()
    };
    let moved = |object: ObjectId, at: usize, from: Zone, to: Zone| {
        matches!(
            history.get(at),
            Some(CommittedEvent::ZoneChange { object: changed, from: was, to: is, .. })
                if *changed == object && *was == from && *is == to
        )
    };
    let entries = battlefield_entries_v1(game, image);
    let &[entry] = entries.as_slice() else {
        return Err(format!("the Image's battlefield entries {entries:?}"));
    };
    if !matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange { from: Zone::Graveyard, controller_before, .. })
            if *controller_before == opponent
    ) {
        return Err(format!(
            "the Image's entry at {entry}: {:?}",
            history.get(entry)
        ));
    }
    let animate_casts = casts_of(card("Animate Dead"));
    let necromancy_casts = casts_of(card("Necromancy"));
    let (&[(animate_at, animate)], &[(necromancy_at, cast)]) =
        (animate_casts.as_slice(), necromancy_casts.as_slice())
    else {
        return Err(format!(
            "the published casts of Animate Dead {animate_casts:?} and Necromancy \
             {necromancy_casts:?}"
        ));
    };
    let aura_moves = r9e_moves_v1(game, animate.spell, animate_at..history.len());
    let (Some(&aura_entry), Some(&aura_left)) = (aura_moves.first(), aura_moves.get(1)) else {
        return Err(format!("the Aura's moves {aura_moves:?}"));
    };
    let published_list: Vec<usize> = (aura_entry + 1..entry)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                    if publication.source.source == animate.spell
                        && publication.evidence_at == aura_entry
                        && publication.source.controller == actor
            )
        })
        .collect();
    let &[published] = published_list.as_slice() else {
        return Err(format!(
            "the Aura's trigger publications {published_list:?}"
        ));
    };
    let necromancy_moves = r9e_moves_v1(game, necromancy, necromancy_at..history.len());
    let angler_moves = r9e_moves_v1(game, angler, necromancy_at..history.len());
    let (Some(&necromancy_entry), Some(&necromancy_left)) =
        (necromancy_moves.first(), necromancy_moves.get(1))
    else {
        return Err(format!("Necromancy's moves {necromancy_moves:?}"));
    };
    let left_under_opponent = matches!(
        history.get(necromancy_left),
        Some(CommittedEvent::ZoneChange { controller_before, .. }) if *controller_before == opponent
    );
    let mut casts_expected = vec![necromancy_at, necromancy_at + 1];
    let (first, last, route) = match answer {
        R9jAnswerV1::Stifle => {
            let stifle_casts = casts_of(card("Stifle"));
            let &[(stifle_at, stifle)] = stifle_casts.as_slice() else {
                return Err(format!("Stifle's casts {stifle_casts:?}"));
            };
            let stifle_moves = r9e_moves_v1(game, stifle.spell, stifle_at..history.len());
            let Some(&stifle_left) = stifle_moves.first() else {
                return Err("Stifle never left the stack".into());
            };
            if stifle.controller != actor
                || stifle_at <= necromancy_entry
                || stifle_left >= entry
                || !moved(stifle.spell, stifle_left, Zone::Stack, Zone::Graveyard)
                || necromancy_left <= entry
                || !angler_moves.is_empty()
            {
                return Err(format!(
                    "Stifle cast at {stifle_at} by {:?}, its moves {stifle_moves:?}; \
                     Necromancy's moves {necromancy_moves:?}; the Angler's moves \
                     {angler_moves:?}; the Image's entry at {entry}",
                    stifle.controller
                ));
            }
            casts_expected.extend([stifle_at, stifle_at + 1]);
            (
                stifle_at,
                stifle_left,
                format!(
                    "Stifle cast at {stifle_at} by the actor, off the stack at {stifle_left}; \
                     Necromancy still on the battlefield, its next move at {necromancy_left}; \
                     the Angler unmoved"
                ),
            )
        }
        R9jAnswerV1::Tidebinder => {
            let casts = casts_of(card("Tishana's Tidebinder"));
            let &[(cast_at, tidebinder)] = casts.as_slice() else {
                return Err(format!("Tidebinder casts {casts:?}"));
            };
            let moves = r9e_moves_v1(game, tidebinder.spell, cast_at..history.len());
            let Some(&entered) = moves.first() else {
                return Err("Tidebinder never left the stack".into());
            };
            if tidebinder.controller != actor
                || cast_at <= necromancy_entry
                || entered >= entry
                || !moved(tidebinder.spell, entered, Zone::Stack, Zone::Battlefield)
                || necromancy_left <= entry
                || !angler_moves.is_empty()
            {
                return Err(format!(
                    "Tidebinder cast at {cast_at}, moves {moves:?}, Necromancy \
                    moves {necromancy_moves:?}, Angler moves {angler_moves:?}"
                ));
            }
            casts_expected.extend([cast_at, cast_at + 1]);
            (
                cast_at,
                entered,
                format!("Tidebinder cast at {cast_at}, entered at {entered}"),
            )
        }
        R9jAnswerV1::Crypt => {
            let &[lost] = angler_moves.as_slice() else {
                return Err(format!("the Angler's moves {angler_moves:?}"));
            };
            if lost <= necromancy_entry
                || lost >= entry
                || necromancy_left <= entry
                || !moved(angler, lost, Zone::Graveyard, Zone::Exile)
            {
                return Err(format!(
                    "the Angler exiled at {lost}, Necromancy's moves {necromancy_moves:?}, the \
                     Image's entry at {entry}"
                ));
            }
            (
                lost,
                lost,
                format!(
                    "the Angler exiled from the graveyard at {lost}; Necromancy still on the \
                     battlefield, its next move at {necromancy_left}"
                ),
            )
        }
        R9jAnswerV1::Disenchant => {
            let disenchant_casts = casts_of(card("Disenchant"));
            let &[(disenchant_at, disenchant)] = disenchant_casts.as_slice() else {
                return Err(format!("Disenchant's casts {disenchant_casts:?}"));
            };
            let disenchant_moves =
                r9e_moves_v1(game, disenchant.spell, disenchant_at..history.len());
            if !angler_moves.is_empty()
                || disenchant.controller != actor
                || disenchant_at <= necromancy_entry
                || necromancy_left >= entry
                || !moved(
                    necromancy,
                    necromancy_left,
                    Zone::Battlefield,
                    Zone::Graveyard,
                )
                || !matches!(disenchant_moves.first(), Some(&at) if at < entry
                    && moved(disenchant.spell, at, Zone::Stack, Zone::Graveyard))
            {
                return Err(format!(
                    "Disenchant cast at {disenchant_at}, its moves {disenchant_moves:?}; \
                     Necromancy's moves {necromancy_moves:?}; the Angler's moves \
                     {angler_moves:?}; the Image's entry at {entry}"
                ));
            }
            casts_expected.extend([disenchant_at, disenchant_at + 1]);
            (
                necromancy_left,
                necromancy_left,
                format!(
                    "Disenchant cast at {disenchant_at} by the actor; Necromancy destroyed at \
                     {necromancy_left}; the Angler unmoved"
                ),
            )
        }
    };
    let find = |test: &dyn Fn(&CommittedEvent) -> bool| -> Vec<usize> {
        (published + 1..entry)
            .filter(|&at| history.get(at).is_some_and(test))
            .collect()
    };
    let casts = find(&|event| {
        matches!(
            event,
            CommittedEvent::PublishedCastIdentityV1 { .. } | CommittedEvent::SpellCast { .. }
        )
    });
    let publications =
        find(&|event| matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { .. }));
    let returns = find(&|event| {
        matches!(
            event,
            CommittedEvent::ZoneChange {
                from: Zone::Graveyard,
                to: Zone::Battlefield,
                ..
            }
        )
    });
    let boundaries = find(&crate::copy_entry_v1::is_step_boundary);
    if animate.controller != actor
        || cast.controller != opponent
        || !left_under_opponent
        || !r9e_moves_v1(game, image, animate_at..entry).is_empty()
        || aura_entry >= entry
        || aura_left <= entry
        || necromancy_at <= published
        || necromancy_entry >= entry
        || !moved(necromancy, necromancy_entry, Zone::Stack, Zone::Battlefield)
        || !battlefield_entries_v1(game, angler).is_empty()
        || casts != casts_expected
        || !publications.is_empty()
        || !returns.is_empty()
        || !boundaries.is_empty()
    {
        return Err(format!(
            "Animate Dead cast at {animate_at} by {:?}, the Aura's moves {aura_moves:?}, the \
             trigger published at {published}; Necromancy cast at {necromancy_at} by {:?}, its \
             moves {necromancy_moves:?} (left under the opponent {left_under_opponent}); casts \
             {casts:?} (expected {casts_expected:?}), publications {publications:?}, returns \
             {returns:?}, step boundaries {boundaries:?} before the Image's entry at {entry}",
            animate.controller, cast.controller
        ));
    }
    let after = r9e_moves_v1(game, image, entry + 1..history.len());
    let &[left] = after.as_slice() else {
        return Err(format!("the Image's moves after its entry {after:?}"));
    };
    let sacrificed: Vec<usize> = (entry + 1..left)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::Sacrificed { object, controller_before, .. })
                    if *object == image && *controller_before == actor
            )
        })
        .collect();
    let receipts = token_receipts_v1(game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let live = game.objects.get(image);
    if sacrificed.len() != 1
        || !moved(image, left, Zone::Battlefield, Zone::Graveyard)
        || !matches!(
            history.get(left),
            Some(CommittedEvent::ZoneChange { controller_before, .. }) if *controller_before == actor
        )
        || created <= entry
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || live.zone != Zone::Graveyard
        || live.controller != opponent
        || live.owner != opponent
    {
        return Err(format!(
            "the Image's sacrifices {sacrificed:?} and departure at {left}: {:?}; the paid copy \
             {paid:?} created at {created}; today {:?} under {:?}, owner {:?}",
            history.get(left),
            live.zone,
            live.controller,
            live.owner
        ));
    }
    let names: Vec<String> = (published + 1..entry)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    Ok((
        [published, necromancy_entry, first, last],
        format!(
            "Animate Dead cast at {animate_at} by the actor, the Aura's entry at {aura_entry}, \
             its trigger published at {published}; Necromancy cast at {necromancy_at} by the \
             opponent, onto the battlefield at {necromancy_entry}, its next move at \
             {necromancy_left} under the opponent; {route}; rows from the trigger's publication \
             to the Image's entry at {entry} {names:?}; the Aura's next move at {aura_left}; \
             the Image sacrificed at {sacrificed:?} and to the graveyard at {left} under the \
             actor; the paid Elves copy {paid:?} created at {created}; today the Image in the \
             graveyard at generation {} under {:?}, owner {:?}",
            live.zone_change_count, live.controller, live.owner
        ),
    ))
}

/// Rulings 1340-1351: `game` with the opponent's Necromancy game played
/// through (`r9j_opposing_necromancy_v1`, then `r9e_animated_next_turn_v1`),
/// its facts recorded as one non-stopping verdict labelled `name`, and the
/// Metamorph copying the paid copy on the actor's next turn: the positions
/// the facts give and the finished game, or why there is none.
fn r9j_opposing_play_v1(
    wrong: &mut Vec<String>,
    actor: PlayerId,
    answer: R9jAnswerV1,
    name: &str,
) -> (Option<[usize; 4]>, Result<GameState, String>) {
    let (settled, objects) = r9j_opposing_necromancy_v1(actor, answer);
    let next_turn = settled.and_then(|game| r9e_animated_next_turn_v1(&game, actor));
    let (positions, line) = match &next_turn {
        Ok(game) => match r9j_opposing_facts_v1(game, actor, objects, answer) {
            Ok((positions, summary)) => (Some(positions), format!("ok {name} facts: {summary}")),
            Err(differs) => (None, format!("WRONG {name} facts: facts differ: {differs}")),
        },
        Err(reason) => (None, format!("WRONG {name} facts: not reached: {reason}")),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_turn.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    (positions, finished)
}

/// Rulings 1340-1351, item 1: the opponent's Necromancy, its trigger aimed
/// at the actor's Gurmag Angler, countered by the actor's Stifle targeting
/// that trigger by its stack identity, while Animate Dead's trigger waits
/// (`r9j_opposing_necromancy_v1`). Necromancy stays on the battlefield
/// until cleanup and the Angler stays in the graveyard; the trigger returns
/// the Image under the actor's control.
/// - Opposing stifle facts: `r9j_opposing_facts_v1`, one diagnostic verdict
///   that never stops the test.
/// - 1: the Metamorph copying the paid copy holds.
/// - 2 to 6 (refused): Stifle's published cast replaced by an unrelated row
///   (missing); its printing rewritten as Dark Ritual (unrelated);
///   Necromancy's entry moved after Stifle's move off the stack, Stifle then
///   cast before Necromancy's trigger existed (out of window); Stifle's
///   move off the stack replaced by an unrelated row (unfinished); Animate
///   Dead's trigger publication under the opponent (conflicting
///   attribution).
/// - 7 (refused): an unexplained Green Insect token for the actor.
/// - 8 (held): Stifle's published cast rewritten unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9j_eternal_opposing_necromancy_stifled() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let insect_def = card(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN);
    let ritual_def = card("Dark Ritual");
    let name = "opposing stifle";
    let (positions, finished) = r9j_opposing_play_v1(&mut wrong, actor, R9jAnswerV1::Stifle, name);
    finished_verdicts_v1(
        &mut wrong,
        "opposing stifle 1: the actor's Stifle countered the opponent's Necromancy trigger \
         while Animate Dead's waited, the Image sacrificed naturally and the opponent played a \
         Forest, the Metamorph copying the paid copy on the actor's next turn",
        &finished,
        &[],
    );
    let stifle_left = positions.map_or(0, |positions| positions[3]);
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let as_ritual: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["PublishedCastIdentityV1"]["receipt"]["public_identity"]["Known"]["card_def"] =
                ritual_def.into();
        })
    };
    let early: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_moved_v1(game, at, stifle_left);
    let opposing: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["CopyProducerAbilityPublishedV1"]["publication"]["source"]["controller"] =
                serde_json::to_value(opponent).unwrap();
        })
    };
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let at = |index: usize| positions.map(|positions| positions[index]);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        at(2),
        &[
            (
                "opposing stifle 2: Stifle's published cast replaced by an unrelated row",
                unrelated,
                true,
            ),
            (
                "opposing stifle 3: Stifle's published printing rewritten as Dark Ritual",
                as_ritual,
                true,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        at(1),
        &[(
            "opposing stifle 4: Necromancy's entry moved after Stifle left the stack",
            early,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        at(3),
        &[(
            "opposing stifle 5: Stifle's move off the stack replaced by an unrelated row",
            unrelated,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        at(0),
        &[(
            "opposing stifle 6: Animate Dead's trigger publication under the opponent's control",
            opposing,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        at(2),
        &[
            (
                "opposing stifle 7: an unexplained Green Insect token for the actor",
                unexplained,
                true,
            ),
            (
                "opposing stifle 8: Stifle's published cast rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1340-1351, item 2: one of the existing explanations of an
/// unmatched Necromancy trigger, isolated with the opponent as
/// Necromancy's caster (so its controller never matches Animate Dead's),
/// labelled `name`: the actor's Tormod's Crypt exiling the Angler (a lost
/// target) or the actor's Disenchant destroying Necromancy (a departed
/// source).
/// - Facts: `r9j_opposing_facts_v1`, one diagnostic verdict that never stops
///   the test.
/// - 1: the Metamorph copying the paid copy holds.
/// - 2 (refused): Animate Dead's trigger publication under the opponent.
/// - 3 (refused): the deciding row replaced by an unrelated row: the lost
///   target is then unrecorded and nothing explains the opponent's trigger,
///   or Necromancy's recorded moves contradict the live card.
/// - 4 (refused): an unexplained Green Insect token for the actor.
/// - 5 (held): the deciding row rewritten unchanged.
fn r9j_opposing_loss_verdicts_v1(answer: R9jAnswerV1, name: &str, what: &str, deciding: &str) {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (positions, finished) = r9j_opposing_play_v1(&mut wrong, actor, answer, name);
    finished_verdicts_v1(
        &mut wrong,
        &format!(
            "{name} 1: {what}, the Image sacrificed naturally and the opponent played a Forest, \
             the Metamorph copying the paid copy on the actor's next turn"
        ),
        &finished,
        &[],
    );
    let opposing: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["CopyProducerAbilityPublishedV1"]["publication"]["source"]["controller"] =
                serde_json::to_value(opponent).unwrap();
        })
    };
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let labels = [
        format!("{name} 2: Animate Dead's trigger publication under the opponent's control"),
        format!("{name} 3: {deciding} replaced by an unrelated row"),
        format!("{name} 4: an unexplained Green Insect token for the actor"),
        format!("{name} 5: {deciding} rewritten unchanged"),
    ];
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        positions.map(|positions| positions[0]),
        &[(labels[0].as_str(), opposing, true)],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        positions.map(|positions| positions[2]),
        &[
            (labels[1].as_str(), unrelated, true),
            (labels[2].as_str(), unexplained, true),
            (labels[3].as_str(), unchanged, false),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1340-1351, item 2, lost target isolated: the opponent's
/// Necromancy, the actor's Tormod's Crypt exiling the Angler
/// (`r9j_opposing_loss_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9j_eternal_opposing_necromancy_lost_target() {
    r9j_opposing_loss_verdicts_v1(
        R9jAnswerV1::Crypt,
        "opposing lost target",
        "the actor's Tormod's Crypt exiled the Angler before the opponent's Necromancy trigger \
         resolved",
        "the Angler's exile",
    );
}

/// Rulings 1340-1351, item 2, lost source isolated: the opponent's
/// Necromancy, destroyed by the actor's Disenchant
/// (`r9j_opposing_loss_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9j_eternal_opposing_necromancy_lost_source() {
    r9j_opposing_loss_verdicts_v1(
        R9jAnswerV1::Disenchant,
        "opposing lost source",
        "the actor's Disenchant destroyed the opponent's Necromancy before its trigger resolved",
        "Necromancy's destruction",
    );
}

/// A flashed Tidebinder can counter the competing Necromancy. Its ability
/// targets a stack item, so only the entry survives as evidence of that
/// opportunity. The live game checks the exact target and its removal.
#[test]
fn flat_v9_round13f_eternal_tidebinder_counters_opposing_necromancy() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let label = "Tidebinder above Animate Dead";
    let (positions, finished) =
        r9j_opposing_play_v1(&mut wrong, actor, R9jAnswerV1::Tidebinder, label);
    finished_verdicts_v1(&mut wrong, label, &finished, &[]);
    let entered = positions.map(|p| p[3]);
    let insect =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        entered,
        &[
            (
                "Tidebinder did not enter",
                &|game, at| {
                    with_history_row_v1(game, at, |row| {
                        row["ZoneChange"]["to"] = serde_json::json!("Graveyard");
                    })
                },
                true,
            ),
            ("Tidebinder entry absent", &r9_unrelated_row_v1, true),
            (
                "Tidebinder with an extra Insect",
                &|game, _| {
                    let mut altered = game.clone();
                    crate::event::propose_and_commit(
                        &mut altered,
                        crate::event::ProposedEvent::create_token(insect, actor),
                    );
                    altered
                },
                true,
            ),
            (
                "Tidebinder entry restored",
                &|game, at| with_history_row_v1(game, at, |_| {}),
                false,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        positions.map(|p| p[1]),
        &[(
            "Tidebinder entered before Necromancy",
            &|game, at| with_history_row_moved_v1(game, at, entered.unwrap()),
            true,
        )],
    );
    finished_b21_verdict_v1(&mut wrong, "Tidebinder after renumbering", actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1353-1367: the three R9K games. In each, an Animate Dead trigger
/// waits for a Phantasmal Image while the Image's owner casts Necromancy,
/// whose trigger targets that same Image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R9kGameV1 {
    /// The actor, after one Forest landfall paid copy, casts Animate Dead on
    /// the opponent's Image; the opponent's Necromancy targets it; the
    /// actor's Stifle targets that trigger and the opponent's Counterspell
    /// counters the Stifle. The opponent's Necromancy returns the Image.
    CounteredStifleOpposing,
    /// The opponent casts Animate Dead on the actor's Image; the actor
    /// animates Tar Pit and its Necromancy targets the Image; the opponent's
    /// Stifle targets that trigger and the actor's Counterspell counters
    /// the Stifle. The actor's Necromancy returns the Image as its land.
    CounteredStifleReturning,
    /// As the second, with the opponent's Tormod's Crypt exiling the
    /// opponent's own graveyard (its Gurmag Angler, never a target) instead
    /// of the Stifle and Counterspell.
    UnrelatedLostTarget,
}

/// Rulings 1353-1367: `kind` played by actual actions in the actor's game
/// with Springheart Nantuko bestowed on its Llanowar Elves and its Creeping
/// Tar Pit, to idle after the Image's return (the Image entering as a copy of
/// the animated Tar Pit). The opposing game first makes one Forest landfall
/// paid copy and casts Animate Dead on the actor's turn; the others cast it
/// on the opponent's turn, the actor animating Tar Pit at its priority with
/// the trigger waiting and floating {1}{G} for its Springheart payment.
/// Returns the game, or why there is none, and the Image and Necromancy.
fn r9k_game_v1(actor: PlayerId, kind: R9kGameV1) -> (Result<GameState, String>, [ObjectId; 2]) {
    let opponent = actor.opponent();
    let opposing = kind == R9kGameV1::CounteredStifleOpposing;
    let (aura_player, necro_player) = if opposing {
        (actor, opponent)
    } else {
        (opponent, actor)
    };
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let image = put(
        &mut state,
        necro_player,
        "Phantasmal Image",
        Zone::Graveyard,
    );
    let animate = put(&mut state, aura_player, "Animate Dead", Zone::Hand);
    let necromancy = put(&mut state, necro_player, "Necromancy", Zone::Hand);
    let crypt = (kind == R9kGameV1::UnrelatedLostTarget).then(|| {
        put(&mut state, opponent, "Gurmag Angler", Zone::Graveyard);
        put(&mut state, opponent, "Tormod's Crypt", Zone::Battlefield)
    });
    let settled = continued_v1(&state, |state| {
        let waiting = |state: &GameState, source: ObjectId| {
            state.stack.iter().any(|item| {
                item.source == source && item.kind == crate::state::StackItemKind::TriggeredAbility
            })
        };
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        if opposing {
            springheart_landfall_v1(state, actor, false);
            add_mana_v1(
                state,
                actor,
                &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
            );
            activate_v1(state, tar_pit, 0, &[]);
            settle_choosing_v1(state, None);
            add_mana_v1(state, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
            cast_v1(state, animate, &[Target::Object(image)]);
        } else {
            let turn = state.turn;
            run_until_v1(
                state,
                |state, decision| {
                    state.active_player == opponent
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
            add_mana_v1(state, opponent, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
            cast_v1(state, animate, &[Target::Object(image)]);
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                        && waiting(state, animate)
                },
                |_, _| None,
            );
            add_mana_v1(
                state,
                actor,
                &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
            );
            activate_v1(state, tar_pit, 0, &[]);
        }
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == necro_player)
                    && waiting(state, animate)
                    && state.stack.len() == 1
                    && engine::object_has_type(state, tar_pit, crate::card_def::CardType::Creature)
                    && state.objects.get(image).zone == Zone::Graveyard
            },
            |_, _| None,
        );
        add_mana_v1(state, necro_player, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        cast_v1(state, necromancy, &[]);
        let aimed = std::cell::Cell::new(false);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && waiting(state, necromancy)
                    && waiting(state, animate)
            },
            |_, decision| match decision {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } if *spell == necromancy && legal_targets.contains(&Target::Object(image)) => {
                    aimed.set(true);
                    Some(Action::ChooseTarget(Target::Object(image)))
                }
                _ => None,
            },
        );
        if !aimed.get() || state.objects.get(image).zone != Zone::Graveyard {
            return Err(format!(
                "setup: Necromancy's trigger aimed at the Image {}, the Image {:?}",
                aimed.get(),
                state.objects.get(image).zone
            ));
        }
        match crypt {
            Some(crypt) => activate_v1(state, crypt, 0, &[Target::Player(opponent)]),
            None => {
                let Some(trigger) = state
                    .stack
                    .iter()
                    .find(|item| {
                        item.source == necromancy
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
                    .map(|item| item.v4.stack_item_id)
                else {
                    return Err("setup: no waiting Necromancy trigger".into());
                };
                let stifle = put(state, aura_player, "Stifle", Zone::Hand);
                add_mana_v1(state, aura_player, &[(ManaColor::U, 1)]);
                cast_stifle_v1(state, stifle, trigger);
                if !state.stack.iter().any(|item| {
                    item.source == stifle && item.targets == [Target::StackItem(trigger)]
                }) {
                    return Err("setup: Stifle does not target Necromancy's trigger".into());
                }
                run_until_v1(
                    state,
                    |state, decision| {
                        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == necro_player)
                            && state.stack.iter().any(|item| item.source == stifle)
                    },
                    |_, _| None,
                );
                let counterspell = put(state, necro_player, "Counterspell", Zone::Hand);
                add_mana_v1(state, necro_player, &[(ManaColor::U, 2)]);
                cast_v1(state, counterspell, &[Target::Object(stifle)]);
            }
        }
        if !opposing {
            add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        }
        entry_choosing_v1(state, image, tar_pit, idle_v1);
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, [image, necromancy])
}

/// Rulings 1353-1367: the facts of an R9K game (`r9k_game_v1`, played on to
/// the actor's next main phase), read from the actual history: the position
/// of the deciding row the edits use (Counterspell's published cast, or the
/// Angler's exile) and a summary, or the first fact that differs.
/// - Every move onto the battlefield, in order: Nantuko from the stack (its
///   bestow), in the opposing game the actor's Forest from its hand, the
///   Aura from the stack under its caster, Necromancy from the stack under
///   its caster, and the Image from its owner's graveyard under its owner.
///   No other land entry of the actor's, and no other return.
/// - Animate Dead's one cast and its trigger's one publication, bound to
///   the Aura's entry by its caster; Necromancy's one cast by the Image's
///   owner after that publication, entering before the Image's entry.
/// - Stifle and Counterspell: Stifle's one cast by the Aura's caster after
///   Necromancy's entry, Counterspell's one cast by the Image's owner after
///   it, Stifle's move from the stack to the graveyard while Counterspell is
///   still there, then Counterspell's, both before the Image's entry.
///   Crypt: the opponent's Angler's one move, from the graveyard to exile,
///   between Necromancy's entry and the Image's.
/// - No other cast, no copy-producer publication and no step boundary from
///   the trigger's publication to the Image's entry; the Image's later moves
///   under its owner, the player whose Necromancy returned it.
/// - One paid copy of the Elves: created before Animate Dead's cast (the
///   Forest's) in the opposing game, after the Image's entry otherwise.
fn r9k_facts_v1(
    game: &GameState,
    actor: PlayerId,
    kind: R9kGameV1,
    [image, necromancy]: [ObjectId; 2],
) -> Result<(usize, String), String> {
    let opponent = actor.opponent();
    let opposing = kind == R9kGameV1::CounteredStifleOpposing;
    let (aura_player, necro_player) = if opposing {
        (actor, opponent)
    } else {
        (opponent, actor)
    };
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let casts_of = |printing: u16| -> Vec<(usize, crate::cast_identity_v1::ReceiptV1)> {
        (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if game.objects.get(receipt.spell).card_def == printing =>
                {
                    Some((at, *receipt))
                }
                _ => None,
            })
            .collect()
    };
    let moved = |object: ObjectId, at: usize, from: Zone, to: Zone| {
        matches!(
            history.get(at),
            Some(CommittedEvent::ZoneChange { object: changed, from: was, to: is, .. })
                if *changed == object && *was == from && *is == to
        )
    };
    let entries: Vec<(usize, String, Zone, PlayerId)> = (0..history.len())
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                controller_before,
            }) => {
                let named = if *object == image {
                    "the Image".to_string()
                } else if *object == necromancy {
                    "Necromancy".to_string()
                } else {
                    game.objects.get(*object).name.clone()
                };
                Some((at, named, *from, *controller_before))
            }
            _ => None,
        })
        .collect();
    let shape: Vec<(String, Zone, PlayerId)> = entries
        .iter()
        .map(|(_, named, from, before)| (named.clone(), *from, *before))
        .collect();
    let mut expected = vec![("Springheart Nantuko".to_string(), Zone::Stack, actor)];
    if opposing {
        expected.push(("Forest".to_string(), Zone::Hand, actor));
    }
    expected.extend([
        ("Animate Dead".to_string(), Zone::Stack, aura_player),
        ("Necromancy".to_string(), Zone::Stack, necro_player),
        ("the Image".to_string(), Zone::Graveyard, necro_player),
    ]);
    if shape != expected {
        return Err(format!("the battlefield entries {entries:?}"));
    }
    let entry = entries.last().map(|&(at, ..)| at).unwrap();
    let necromancy_entry = entries[entries.len() - 2].0;
    let animate_casts = casts_of(card("Animate Dead"));
    let necromancy_casts = casts_of(card("Necromancy"));
    let (&[(animate_at, animate)], &[(necromancy_at, cast)]) =
        (animate_casts.as_slice(), necromancy_casts.as_slice())
    else {
        return Err(format!(
            "the published casts of Animate Dead {animate_casts:?} and Necromancy \
             {necromancy_casts:?}"
        ));
    };
    let aura_entry = entries[entries.len() - 3].0;
    let published_list: Vec<usize> = (aura_entry + 1..entry)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                    if publication.source.source == animate.spell
                        && publication.evidence_at == aura_entry
                        && publication.source.controller == aura_player
            )
        })
        .collect();
    let &[published] = published_list.as_slice() else {
        return Err(format!(
            "the Aura's trigger publications {published_list:?}"
        ));
    };
    if animate.controller != aura_player
        || cast.controller != necro_player
        || animate_at >= aura_entry
        || necromancy_at <= published
        || necromancy_at >= necromancy_entry
    {
        return Err(format!(
            "Animate Dead cast at {animate_at} by {:?}, the Aura's entry at {aura_entry}, the \
             trigger published at {published}; Necromancy cast at {necromancy_at} by {:?}, its \
             entry at {necromancy_entry}",
            animate.controller, cast.controller
        ));
    }
    let mut casts_expected = vec![necromancy_at, necromancy_at + 1];
    let (deciding, route) = if kind == R9kGameV1::UnrelatedLostTarget {
        let angler = (0..history.len()).find_map(|at| match history.get(at) {
            Some(CommittedEvent::ZoneChange {
                object,
                from: Zone::Graveyard,
                to: Zone::Exile,
                ..
            }) if game.objects.get(*object).card_def == card("Gurmag Angler") => Some(at),
            _ => None,
        });
        let Some(lost) = angler.filter(|&lost| necromancy_entry < lost && lost < entry) else {
            return Err(format!(
                "the Angler's exile at {angler:?}, Necromancy's entry at {necromancy_entry}, \
                 the Image's at {entry}"
            ));
        };
        (
            lost,
            format!("the opponent's Angler exiled from its graveyard at {lost}"),
        )
    } else {
        let stifle_casts = casts_of(card("Stifle"));
        let counter_casts = casts_of(card("Counterspell"));
        let (&[(stifle_at, stifle)], &[(counter_at, counter)]) =
            (stifle_casts.as_slice(), counter_casts.as_slice())
        else {
            return Err(format!(
                "the casts of Stifle {stifle_casts:?} and Counterspell {counter_casts:?}"
            ));
        };
        let stifle_moves = r9e_moves_v1(game, stifle.spell, stifle_at..history.len());
        let counter_moves = r9e_moves_v1(game, counter.spell, counter_at..history.len());
        let (Some(&stifle_left), Some(&counter_left)) =
            (stifle_moves.first(), counter_moves.first())
        else {
            return Err(format!(
                "Stifle's moves {stifle_moves:?} and Counterspell's {counter_moves:?}"
            ));
        };
        if stifle.controller != aura_player
            || counter.controller != necro_player
            || stifle_at <= necromancy_entry
            || counter_at <= stifle_at
            || stifle_left <= counter_at
            || counter_left <= stifle_left
            || counter_left >= entry
            || !moved(stifle.spell, stifle_left, Zone::Stack, Zone::Graveyard)
            || !moved(counter.spell, counter_left, Zone::Stack, Zone::Graveyard)
        {
            return Err(format!(
                "Stifle cast at {stifle_at} by {:?}, its moves {stifle_moves:?}; Counterspell \
                 cast at {counter_at} by {:?}, its moves {counter_moves:?}; the Image's entry at \
                 {entry}",
                stifle.controller, counter.controller
            ));
        }
        casts_expected.extend([stifle_at, stifle_at + 1, counter_at, counter_at + 1]);
        (
            counter_at,
            format!(
                "Stifle cast at {stifle_at} by {:?}, Counterspell cast at {counter_at} by {:?}; \
                 Stifle off the stack at {stifle_left} while Counterspell was there, \
                 Counterspell at {counter_left}",
                stifle.controller, counter.controller
            ),
        )
    };
    let find = |test: &dyn Fn(&CommittedEvent) -> bool| -> Vec<usize> {
        (published + 1..entry)
            .filter(|&at| history.get(at).is_some_and(test))
            .collect()
    };
    let casts = find(&|event| {
        matches!(
            event,
            CommittedEvent::PublishedCastIdentityV1 { .. } | CommittedEvent::SpellCast { .. }
        )
    });
    let publications =
        find(&|event| matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { .. }));
    let boundaries = find(&crate::copy_entry_v1::is_step_boundary);
    let after = r9e_moves_v1(game, image, entry + 1..history.len());
    let departures_under_owner = after.iter().all(|&at| {
        matches!(
            history.get(at),
            Some(CommittedEvent::ZoneChange { controller_before, .. })
                if *controller_before == necro_player
        )
    });
    let receipts = token_receipts_v1(game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let paid_in_place = if opposing {
        created < animate_at
    } else {
        created > entry
    };
    if casts != casts_expected
        || !publications.is_empty()
        || !boundaries.is_empty()
        || !departures_under_owner
        || !paid_in_place
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || game.objects.get(image).owner != necro_player
    {
        return Err(format!(
            "casts {casts:?} (expected {casts_expected:?}), publications {publications:?}, step \
             boundaries {boundaries:?}; the Image's moves after its entry {after:?} (under its \
             owner {departures_under_owner}); the paid copy {paid:?} created at {created}"
        ));
    }
    let names: Vec<String> = (published + 1..entry)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    let live = game.objects.get(image);
    Ok((
        deciding,
        format!(
            "Animate Dead cast at {animate_at} by {aura_player:?}, the Aura's entry at \
             {aura_entry}, its trigger published at {published}; Necromancy cast at \
             {necromancy_at} by {necro_player:?}, onto the battlefield at {necromancy_entry}; \
             {route}; rows from the trigger's publication to the Image's entry at {entry} \
             {names:?}; the Image from its owner's graveyard under {necro_player:?}, its later \
             moves {after:?} under its owner; the paid Elves copy {paid:?} created at {created}; \
             today the Image {:?} at generation {} under {:?}, owner {:?}; battlefield entries \
             {shape:?}",
            live.zone, live.zone_change_count, live.controller, live.owner
        ),
    ))
}

/// Rulings 1353-1367: the verdicts of one R9K game (`kind`), labelled
/// `name`, played on to the actor's next main phase.
/// - Facts: `r9k_facts_v1`, one diagnostic verdict that never stops the
///   test.
/// - 1: the Metamorph copying the actor's one paid copy holds.
/// - 2 (refused): an unexplained Green Insect token for the actor.
/// - With `removal`: 3 (held), the deciding row replaced by an unrelated
///   row: the actor's credit never rested on it.
/// - Then (held): the deciding row rewritten unchanged.
fn r9k_verdicts_v1(kind: R9kGameV1, name: &str, what: &str, deciding: &str, removal: bool) {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (settled, objects) = r9k_game_v1(actor, kind);
    let next_main = settled.and_then(|game| {
        continued_v1(&game, |state| {
            let turn = state.turn;
            run_until_v1(
                state,
                |state, decision| {
                    state.active_player == actor
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
            Ok(())
        })
    });
    let (position, line) = match &next_main {
        Ok(game) => match r9k_facts_v1(game, actor, kind, objects) {
            Ok((position, summary)) => (Some(position), format!("ok {name} facts: {summary}")),
            Err(differs) => (None, format!("WRONG {name} facts: facts differ: {differs}")),
        },
        Err(reason) => (None, format!("WRONG {name} facts: not reached: {reason}")),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_main.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        &format!("{name} 1: {what}, the Metamorph copying the actor's paid copy"),
        &finished,
        &[],
    );
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let labels = [
        format!("{name} 2: an unexplained Green Insect token for the actor"),
        format!("{name} 3: {deciding} replaced by an unrelated row"),
        format!("{name} 4: {deciding} rewritten unchanged"),
    ];
    let mut edits: Vec<R9eEditV1<'_>> = vec![(labels[0].as_str(), unexplained, true)];
    if removal {
        edits.push((labels[1].as_str(), unrelated, false));
    }
    edits.push((labels[2].as_str(), unchanged, false));
    r9e_edit_verdicts_v1(&mut wrong, &finished, position, &edits);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1353-1367, item 1, the direct over-credit control: the
/// opponent's Necromancy returns the Image under the opponent once its
/// Stifle is countered, while the actor's Animate Dead trigger still waits;
/// the actor's only landfall is its earlier Forest (`r9k_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9k_eternal_countered_stifle_opposing() {
    r9k_verdicts_v1(
        R9kGameV1::CounteredStifleOpposing,
        "countered stifle opposing",
        "the opponent's Counterspell countered the actor's Stifle and the opponent's Necromancy \
         returned the Image while the actor's Animate Dead waited, the actor's next turn",
        "Counterspell's published cast",
        false,
    );
}

/// Rulings 1353-1367, item 1, the returning player's genuine copy: the
/// actor's Necromancy returns the actor's Image as its land once the
/// opponent's Stifle is countered, while the opponent's Animate Dead
/// trigger waits; the Image is the actor's only landfall, and it pays for
/// the copy of the Elves (`r9k_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9k_eternal_countered_stifle_returning() {
    r9k_verdicts_v1(
        R9kGameV1::CounteredStifleReturning,
        "countered stifle returning",
        "the actor's Counterspell countered the opponent's Stifle and the actor's Necromancy \
         returned the Image as its land while the opponent's Animate Dead waited, the actor's \
         next turn",
        "Counterspell's published cast",
        false,
    );
}

/// Rulings 1353-1367, item 2: the actor's Necromancy returns the actor's
/// Image as its land while the opponent's Animate Dead trigger waits and the
/// opponent's Tormod's Crypt exiles the opponent's own Angler, a compatible
/// lost target that was never Necromancy's (`r9k_verdicts_v1`). Removing
/// that exile changes nothing for the actor.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9k_eternal_unrelated_lost_target() {
    r9k_verdicts_v1(
        R9kGameV1::UnrelatedLostTarget,
        "unrelated lost target",
        "the opponent's Tormod's Crypt exiled its own Angler and the actor's Necromancy returned \
         the Image as its land while the opponent's Animate Dead waited, the actor's next turn",
        "the Angler's exile",
        true,
    );
}

/// Rulings 1369-1381: how Necromancy comes to return the Image in an R9L
/// game, where the Phantasmal Image belongs to the other player, not to
/// Necromancy's caster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R9lRouteV1 {
    /// The owner's Animate Dead trigger waits for the Image; the owner's
    /// Stifle targets Necromancy's trigger and the caster's Counterspell
    /// counters the Stifle.
    Countered,
    /// The owner's Animate Dead trigger waits for the Image, with no answer.
    Waiting,
    /// No Animate Dead at all.
    Direct,
    /// As `Direct`, and with Necromancy's trigger aimed at the Image the
    /// caster's Tormod's Crypt exiles the caster's own graveyard, an
    /// unrelated Gurmag Angler in it (rulings 1383-1393).
    DirectLost,
    /// As `DirectLost`, and the owner's Stifle counters the Crypt's ability,
    /// so the Angler stays (rulings 1394-1405).
    CryptStifled,
    /// As `Direct`, and with Necromancy's trigger aimed at the Image, at
    /// `actor`'s priority, its Goblin Welder exchanges the owner's Mind Stone
    /// for the Hollow One in the owner's graveyard (rulings 1426-1436, the
    /// R9P action).
    Welded,
    /// Flash puts in Karmic Guide, whose trigger returns the caster's
    /// own Angler while Necromancy waits for the opponent's Image.
    Guided,
    /// An instant returns the caster's own top creature while the trigger waits.
    SpellReturn(&'static str, Zone),
    /// Round 13b of PR #1173 (rulings 1539-1546): as `Direct`, with Emeritus
    /// of Ideation entering prepared for Necromancy's caster before its cast,
    /// and that caster answering the trigger aimed at the Image with the
    /// prepared Ancestral Recall, cast from exile.
    Prepared,
    /// Round 13d of PR #1173 (rulings 1600-1609): as `Direct`, with
    /// Necromancy cast as though it had flash above an earlier spell of its
    /// caster's still on the stack (`true`: the prepared Ancestral Recall,
    /// Emeritus of Ideation entering first; `false`: Dark Ritual), and the
    /// owner's Spellstutter Sprite, cast above the waiting trigger, entering
    /// and countering that earlier spell.
    SpriteBelow(bool),
    /// Round 13e of PR #1173 (rulings 1610-1619): as `SpriteBelow(true)`,
    /// and with the Sprite's trigger waiting on top, aimed at the prepared
    /// Ancestral Recall, the caster answers it with a spell
    /// (`R13eAnswerV1`) that completes before the trigger resolves.
    SpriteAnswered(R13eAnswerV1),
}

/// Round 13e of PR #1173 (rulings 1610-1619): a spell answering
/// Spellstutter Sprite's waiting trigger and completing before it resolves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R13eAnswerV1 {
    /// Dark Ritual, unrelated to the counter.
    Ritual,
    /// Lightning Bolt at the other player's Gurmag Angler, which survives:
    /// a response with its own `Targeted` row.
    Bolt,
}

/// Rulings 1369-1381: an R9L game played by actual actions in `actor`'s
/// game with Springheart Nantuko bestowed on its Llanowar Elves and its
/// Creeping Tar Pit, to idle after Necromancy's return of the Image as a
/// copy of the animated Tar Pit. Necromancy's caster is `actor` when
/// `returning` (floating {1}{G} for its Springheart payment, the Image then
/// its only landfall) and the opponent otherwise (after `actor`'s one
/// Forest landfall paid copy). The Image lies in the other player's
/// graveyard, its owner's, and in `route`'s Animate Dead games the owner
/// casts Animate Dead on it; `DirectLost`, `CryptStifled`, `Welded`,
/// `Prepared`, `SpriteBelow` and `SpriteAnswered` play as `Direct`.
/// - On the actor's turn: the opposing Animate Dead games (the actor
///   animates Tar Pit and casts Animate Dead, and the opponent casts
///   Necromancy with the trigger waiting) and the returning direct game
///   (the actor animates Tar Pit and casts Necromancy).
/// - On the opponent's next turn: the returning Animate Dead games (the
///   opponent casts Animate Dead, the actor animates Tar Pit at its
///   priority with the trigger waiting and then casts Necromancy) and the
///   opposing direct game (the opponent casts Necromancy and the actor
///   animates Tar Pit in response).
///
/// Returns the game, or why there is none, and the Image and Necromancy.
fn r9l_game_v1(
    actor: PlayerId,
    returning: bool,
    route: R9lRouteV1,
) -> (Result<GameState, String>, [ObjectId; 2]) {
    let opponent = actor.opponent();
    let caster = if returning { actor } else { opponent };
    let owner = caster.opponent();
    let direct = matches!(
        route,
        R9lRouteV1::Direct
            | R9lRouteV1::DirectLost
            | R9lRouteV1::CryptStifled
            | R9lRouteV1::Welded
            | R9lRouteV1::Guided
            | R9lRouteV1::SpellReturn(..)
            | R9lRouteV1::Prepared
            | R9lRouteV1::SpriteBelow(..)
            | R9lRouteV1::SpriteAnswered(..)
    );
    let actor_turn = returning == direct;
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let tar_pit = put(&mut state, actor, "Creeping Tar Pit", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let image = put(&mut state, owner, "Phantasmal Image", Zone::Graveyard);
    let necromancy = put(&mut state, caster, "Necromancy", Zone::Hand);
    let animate = (!direct).then(|| put(&mut state, owner, "Animate Dead", Zone::Hand));
    let crypt = matches!(route, R9lRouteV1::DirectLost | R9lRouteV1::CryptStifled).then(|| {
        put(&mut state, caster, "Gurmag Angler", Zone::Graveyard);
        put(&mut state, caster, "Tormod's Crypt", Zone::Battlefield)
    });
    let angler = matches!(route, R9lRouteV1::Guided | R9lRouteV1::SpellReturn(..))
        .then(|| put(&mut state, actor, "Gurmag Angler", Zone::Graveyard));
    let welder = (route == R9lRouteV1::Welded).then(|| {
        let welder = put(&mut state, actor, "Goblin Welder", Zone::Battlefield);
        let stone = put(&mut state, owner, "Mind Stone", Zone::Battlefield);
        let hollow = put(&mut state, owner, "Hollow One", Zone::Graveyard);
        [welder, stone, hollow]
    });
    let emeritus = matches!(
        route,
        R9lRouteV1::Prepared | R9lRouteV1::SpriteBelow(true) | R9lRouteV1::SpriteAnswered(..)
    )
    .then(|| put(&mut state, caster, "Emeritus of Ideation", Zone::Hand));
    // Round 13e: the owner's Gurmag Angler, which the caster's Lightning
    // Bolt damages without killing.
    let bolt_target = (route == R9lRouteV1::SpriteAnswered(R13eAnswerV1::Bolt))
        .then(|| put(&mut state, owner, "Gurmag Angler", Zone::Battlefield));
    let settled = continued_v1(&state, |state| {
        let waiting = |state: &GameState, source: ObjectId| {
            state.stack.iter().any(|item| {
                item.source == source && item.kind == crate::state::StackItemKind::TriggeredAbility
            })
        };
        let animated = |state: &GameState| {
            engine::object_has_type(state, tar_pit, crate::card_def::CardType::Creature)
        };
        let animate_tar_pit = |state: &mut GameState| {
            add_mana_v1(
                state,
                actor,
                &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
            );
            activate_v1(state, tar_pit, 0, &[]);
        };
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        if !returning {
            springheart_landfall_v1(state, actor, false);
        }
        if actor_turn {
            animate_tar_pit(state);
            settle_choosing_v1(state, None);
            if let Some(animate) = animate {
                add_mana_v1(state, owner, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
                cast_v1(state, animate, &[Target::Object(image)]);
            }
        } else {
            let turn = state.turn;
            run_until_v1(
                state,
                |state, decision| {
                    state.active_player == opponent
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
            if let Some(animate) = animate {
                add_mana_v1(state, owner, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
                cast_v1(state, animate, &[Target::Object(image)]);
                run_until_v1(
                    state,
                    |state, decision| {
                        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                            && waiting(state, animate)
                    },
                    |_, _| None,
                );
                animate_tar_pit(state);
            }
        }
        if let Some(animate) = animate {
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && waiting(state, animate)
                        && state.stack.len() == 1
                        && animated(state)
                        && state.objects.get(image).zone == Zone::Graveyard
                },
                |_, _| None,
            );
        }
        // Emeritus of Ideation enters prepared for Necromancy's caster, its
        // Ancestral Recall copy waiting in exile.
        let prepared = match emeritus {
            Some(emeritus) => {
                add_mana_v1(state, caster, &[(ManaColor::U, 2), (ManaColor::C, 3)]);
                cast_v1(state, emeritus, &[]);
                settle_choosing_v1(state, None);
                let copy = state
                    .exile
                    .iter()
                    .copied()
                    .find(|&id| state.objects.get(id).name == "Ancestral Recall");
                let zone = state.objects.get(emeritus).zone;
                if zone != Zone::Battlefield || copy.is_none() {
                    return Err(format!(
                        "setup: Emeritus of Ideation {zone:?}, its prepared copy {copy:?}"
                    ));
                }
                copy
            }
            None => None,
        };
        // Round 13d: the caster's earlier spell, still on the stack at its
        // own priority when Necromancy is cast above it.
        let below_prepared = match route {
            R9lRouteV1::SpriteBelow(prepared_below) => Some(prepared_below),
            R9lRouteV1::SpriteAnswered(_) => Some(true),
            _ => None,
        };
        let below = if let Some(prepared_below) = below_prepared {
            let spell = match prepared {
                Some(copy) if prepared_below => copy,
                _ => put(state, caster, "Dark Ritual", Zone::Hand),
            };
            if prepared_below {
                add_mana_v1(state, caster, &[(ManaColor::U, 1)]);
                cast_v1(state, spell, &[Target::Player(caster)]);
            } else {
                add_mana_v1(state, caster, &[(ManaColor::B, 1)]);
                cast_v1(state, spell, &[]);
            }
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state.stack.last().is_some_and(|item| item.source == spell)
                },
                |_, _| None,
            );
            Some(spell)
        } else {
            None
        };
        add_mana_v1(state, caster, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        cast_v1(state, necromancy, &[]);
        if direct && !returning {
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                        && state.stack.iter().any(|item| item.source == necromancy)
                },
                |_, _| None,
            );
            animate_tar_pit(state);
        }
        let aimed = std::cell::Cell::new(false);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && waiting(state, necromancy)
                    && animate.is_none_or(|animate| waiting(state, animate))
                    && animated(state)
            },
            |_, decision| match decision {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } if *spell == necromancy && legal_targets.contains(&Target::Object(image)) => {
                    aimed.set(true);
                    Some(Action::ChooseTarget(Target::Object(image)))
                }
                _ => None,
            },
        );
        if !aimed.get() || state.objects.get(image).zone != Zone::Graveyard {
            return Err(format!(
                "setup: Necromancy's trigger aimed at the Image {}, the Image {:?}",
                aimed.get(),
                state.objects.get(image).zone
            ));
        }
        if let Some(crypt) = crypt {
            activate_v1(state, crypt, 0, &[Target::Player(caster)]);
            if route == R9lRouteV1::CryptStifled {
                // The target choice is pending until Advance publishes the ability.
                assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
                let ability = state
                    .stack
                    .iter()
                    .find(|item| {
                        item.source == crypt
                            && item.kind == crate::state::StackItemKind::ActivatedAbility
                            && item.targets == [Target::Player(caster)]
                    })
                    .map(|item| item.v4.stack_item_id);
                let trigger_on_image = state.stack.iter().any(|item| {
                    item.source == necromancy
                        && item.kind == crate::state::StackItemKind::TriggeredAbility
                        && item.targets == [Target::Object(image)]
                });
                let (Some(ability), true) = (ability, trigger_on_image) else {
                    return Err(format!(
                        "setup: the Crypt's ability at its caster {ability:?}, Necromancy's \
                         trigger at the Image {trigger_on_image}"
                    ));
                };
                run_until_v1(
                    state,
                    |state, decision| {
                        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == owner)
                            && state
                                .stack
                                .iter()
                                .any(|item| item.v4.stack_item_id == ability)
                    },
                    |_, _| None,
                );
                let stifle = put(state, owner, "Stifle", Zone::Hand);
                add_mana_v1(state, owner, &[(ManaColor::U, 1)]);
                cast_stifle_v1(state, stifle, ability);
                if !state.stack.iter().any(|item| {
                    item.source == stifle && item.targets == [Target::StackItem(ability)]
                }) {
                    return Err("setup: Stifle does not target the Crypt's ability".into());
                }
            }
        }
        if let Some(angler) = angler {
            if let R9lRouteV1::SpellReturn(name, origin) = route {
                return_angler_above_necromancy_v1(state, actor, necromancy, angler, name, origin);
            } else {
                r11_flash_above_necromancy_v1(state, actor, necromancy, angler);
            }
        }
        if let Some([welder, stone, hollow]) = welder {
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                        && waiting(state, necromancy)
                },
                |_, _| None,
            );
            activate_v1(
                state,
                welder,
                0,
                &[Target::Object(stone), Target::Object(hollow)],
            );
        }
        if let (R9lRouteV1::Prepared, Some(copy)) = (route, prepared) {
            prepared_recall_above_necromancy_v1(state, caster, necromancy, image, copy);
        }
        if let Some(spell) = below {
            let trigger_on_top = |state: &GameState| {
                state.stack.last().is_some_and(|item| {
                    item.source == necromancy
                        && item.kind == crate::state::StackItemKind::TriggeredAbility
                })
            };
            let (_, offered) = match route {
                R9lRouteV1::SpriteAnswered(answer) => {
                    sprite_answered_v1(state, (owner, caster), trigger_on_top, spell, |state| {
                        r13e_answer_v1(state, caster, answer, bolt_target)
                    })
                }
                _ => sprite_counters_spell_v1(state, owner, trigger_on_top, spell),
            };
            if !offered.is_empty() && offered != [Target::Object(spell)] {
                return Err(format!("setup: the Sprite's trigger offered {offered:?}"));
            }
            if state.objects.get(image).zone != Zone::Graveyard {
                return Err("setup: the Image left its graveyard before the return".into());
            }
        }
        if route == R9lRouteV1::Countered {
            let Some(trigger) = state
                .stack
                .iter()
                .find(|item| {
                    item.source == necromancy
                        && item.kind == crate::state::StackItemKind::TriggeredAbility
                })
                .map(|item| item.v4.stack_item_id)
            else {
                return Err("setup: no waiting Necromancy trigger".into());
            };
            let stifle = put(state, owner, "Stifle", Zone::Hand);
            add_mana_v1(state, owner, &[(ManaColor::U, 1)]);
            cast_stifle_v1(state, stifle, trigger);
            if !state
                .stack
                .iter()
                .any(|item| item.source == stifle && item.targets == [Target::StackItem(trigger)])
            {
                return Err("setup: Stifle does not target Necromancy's trigger".into());
            }
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state.stack.iter().any(|item| item.source == stifle)
                },
                |_, _| None,
            );
            let counterspell = put(state, caster, "Counterspell", Zone::Hand);
            add_mana_v1(state, caster, &[(ManaColor::U, 2)]);
            cast_v1(state, counterspell, &[Target::Object(stifle)]);
        }
        if returning {
            add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        }
        entry_choosing_v1(state, image, tar_pit, idle_v1);
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, [image, necromancy])
}

/// Rulings 1369-1381: the facts of an R9L game (`r9l_game_v1`, played on to
/// the actor's next main phase), read from the actual history: the position
/// of Necromancy's published cast (the row the edits use) and a summary, or
/// the first fact that differs.
/// - The earlier owner: every move onto the battlefield, in order: Nantuko
///   from the stack (its bestow), in the opposing games the actor's Forest
///   from its hand, in the Animate Dead games the Aura from the stack under
///   the owner, Necromancy from the stack under its caster, and the Image
///   from the owner's graveyard, its controller before the move the owner,
///   who still owns it. No other entry.
/// - The return: Necromancy's one published cast, by its caster, before its
///   entry, with no step boundary from that cast to the Image's entry. In
///   the Animate Dead games, Animate Dead's one cast by the owner and its
///   trigger's one publication, bound to the Aura's entry by the owner,
///   before Necromancy's cast; in the direct games no Animate Dead cast.
///   Countered: Stifle's one cast by the owner after Necromancy's entry,
///   Counterspell's by the caster after it, Stifle's move from the stack to
///   the graveyard while Counterspell is still there, then Counterspell's,
///   both before the Image's entry. `DirectLost`: the caster's Gurmag
///   Angler's one move, from the caster's graveyard to exile, between
///   Necromancy's entry and the Image's, and the Image unmoved in the
///   owner's graveyard over that time. `CryptStifled`: the caster's
///   Crypt's one move in that time, from the battlefield to the graveyard
///   under the caster (its cost), then Stifle's one cast by the owner and
///   its move from the stack to the graveyard, both before the Image's
///   entry; the caster's Angler never moved and still in its graveyard, and
///   the Image unmoved over that time. `Welded`: after Necromancy's entry
///   the Welder's one tap and then its one publication, by the actor,
///   naming the owner's Mind Stone and Hollow One; the owner's one
///   sacrifice of Mind Stone and its one move, to the graveyard, after that
///   publication; and Hollow One's only move, its entry from the owner's
///   graveyard, after it and before the Image's; the Image unmoved over that
///   time. No other cast and no other copy-producer publication from the
///   trigger's publication (in the direct games, Necromancy's entry) to the
///   Image's entry.
/// - The actual control, read apart from the owner: the Image's first move
///   after its entry, from the battlefield to the graveyard under the
///   caster, and Necromancy's first move after it, the same; the Image in a
///   graveyard today. `Welded`: Necromancy's departure before the Image's,
///   and no record of Necromancy's (`eternal_cube_c5c_v1`, `necromancies`)
///   left today.
/// - The payment: one paid copy of the Elves, the actor's, whose receipt
///   names an actor's Springheart Nantuko as its producer, created after
///   the Image's entry in the returning games and before Necromancy's cast
///   otherwise.
fn r9l_facts_v1(
    game: &GameState,
    actor: PlayerId,
    returning: bool,
    route: R9lRouteV1,
    [image, necromancy]: [ObjectId; 2],
) -> Result<(usize, String), String> {
    let opponent = actor.opponent();
    let caster = if returning { actor } else { opponent };
    let owner = caster.opponent();
    let direct = matches!(
        route,
        R9lRouteV1::Direct
            | R9lRouteV1::DirectLost
            | R9lRouteV1::CryptStifled
            | R9lRouteV1::Welded
            | R9lRouteV1::Guided
            | R9lRouteV1::SpellReturn(..)
    );
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let casts_of = |printing: u16| -> Vec<(usize, crate::cast_identity_v1::ReceiptV1)> {
        (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if game.objects.get(receipt.spell).card_def == printing =>
                {
                    Some((at, *receipt))
                }
                _ => None,
            })
            .collect()
    };
    let moved = |object: ObjectId, at: usize, from: Zone, to: Zone| {
        matches!(
            history.get(at),
            Some(CommittedEvent::ZoneChange { object: changed, from: was, to: is, .. })
                if *changed == object && *was == from && *is == to
        )
    };
    let entries: Vec<(usize, String, Zone, PlayerId)> = (0..history.len())
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                controller_before,
            }) => {
                let named = if *object == image {
                    "the Image".to_string()
                } else if *object == necromancy {
                    "Necromancy".to_string()
                } else {
                    game.objects.get(*object).name.clone()
                };
                Some((at, named, *from, *controller_before))
            }
            _ => None,
        })
        .collect();
    let shape: Vec<(String, Zone, PlayerId)> = entries
        .iter()
        .map(|(_, named, from, before)| (named.clone(), *from, *before))
        .collect();
    let mut expected = vec![("Springheart Nantuko".to_string(), Zone::Stack, actor)];
    if !returning {
        expected.push(("Forest".to_string(), Zone::Hand, actor));
    }
    if !direct {
        expected.push(("Animate Dead".to_string(), Zone::Stack, owner));
    }
    expected.push(("Necromancy".to_string(), Zone::Stack, caster));
    if route == R9lRouteV1::Welded {
        expected.push(("Hollow One".to_string(), Zone::Graveyard, owner));
    }
    expected.push(("the Image".to_string(), Zone::Graveyard, owner));
    let live = game.objects.get(image);
    if shape != expected || live.owner != owner {
        return Err(format!(
            "the battlefield entries {entries:?}, the Image's owner {:?}",
            live.owner
        ));
    }
    let entry = entries[entries.len() - 1].0;
    let welded_entry = (route == R9lRouteV1::Welded).then(|| entries[entries.len() - 2].0);
    let necromancy_entry = entries[entries.len() - 2 - usize::from(welded_entry.is_some())].0;
    let necromancy_casts = casts_of(card("Necromancy"));
    let &[(necromancy_at, cast)] = necromancy_casts.as_slice() else {
        return Err(format!(
            "the published casts of Necromancy {necromancy_casts:?}"
        ));
    };
    let animate_casts = casts_of(card("Animate Dead"));
    let (start, animated) = if direct {
        if !animate_casts.is_empty() {
            return Err(format!(
                "the published casts of Animate Dead {animate_casts:?}"
            ));
        }
        (necromancy_entry, "no Animate Dead".to_string())
    } else {
        let &[(animate_at, animate)] = animate_casts.as_slice() else {
            return Err(format!(
                "the published casts of Animate Dead {animate_casts:?}"
            ));
        };
        let aura_entry = entries[entries.len() - 3].0;
        let published_list: Vec<usize> = (aura_entry + 1..entry)
            .filter(|&at| {
                matches!(
                    history.get(at),
                    Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                        if publication.source.source == animate.spell
                            && publication.evidence_at == aura_entry
                            && publication.source.controller == owner
                )
            })
            .collect();
        let &[published] = published_list.as_slice() else {
            return Err(format!(
                "the Aura's trigger publications {published_list:?}"
            ));
        };
        if animate.controller != owner || animate_at >= aura_entry || necromancy_at <= published {
            return Err(format!(
                "Animate Dead cast at {animate_at} by {:?}, the Aura's entry at {aura_entry}, \
                 the trigger published at {published}; Necromancy cast at {necromancy_at}",
                animate.controller
            ));
        }
        (
            published,
            format!(
                "Animate Dead cast at {animate_at} by {owner:?}, the Aura's entry at \
                 {aura_entry}, its trigger published at {published}"
            ),
        )
    };
    if cast.controller != caster || necromancy_at >= necromancy_entry {
        return Err(format!(
            "Necromancy cast at {necromancy_at} by {:?}, its entry at {necromancy_entry}",
            cast.controller
        ));
    }
    let mut casts_expected = if direct {
        Vec::new()
    } else {
        vec![necromancy_at, necromancy_at + 1]
    };
    let mut publications_expected = Vec::new();
    let answer = if route == R9lRouteV1::Countered {
        let stifle_casts = casts_of(card("Stifle"));
        let counter_casts = casts_of(card("Counterspell"));
        let (&[(stifle_at, stifle)], &[(counter_at, counter)]) =
            (stifle_casts.as_slice(), counter_casts.as_slice())
        else {
            return Err(format!(
                "the casts of Stifle {stifle_casts:?} and Counterspell {counter_casts:?}"
            ));
        };
        let stifle_moves = r9e_moves_v1(game, stifle.spell, stifle_at..history.len());
        let counter_moves = r9e_moves_v1(game, counter.spell, counter_at..history.len());
        let (Some(&stifle_left), Some(&counter_left)) =
            (stifle_moves.first(), counter_moves.first())
        else {
            return Err(format!(
                "Stifle's moves {stifle_moves:?} and Counterspell's {counter_moves:?}"
            ));
        };
        if stifle.controller != owner
            || counter.controller != caster
            || stifle_at <= necromancy_entry
            || counter_at <= stifle_at
            || stifle_left <= counter_at
            || counter_left <= stifle_left
            || counter_left >= entry
            || !moved(stifle.spell, stifle_left, Zone::Stack, Zone::Graveyard)
            || !moved(counter.spell, counter_left, Zone::Stack, Zone::Graveyard)
        {
            return Err(format!(
                "Stifle cast at {stifle_at} by {:?}, its moves {stifle_moves:?}; Counterspell \
                 cast at {counter_at} by {:?}, its moves {counter_moves:?}; the Image's entry at \
                 {entry}",
                stifle.controller, counter.controller
            ));
        }
        casts_expected.extend([stifle_at, stifle_at + 1, counter_at, counter_at + 1]);
        format!(
            "Stifle cast at {stifle_at} by {owner:?}, Counterspell cast at {counter_at} by \
             {caster:?}; Stifle off the stack at {stifle_left} while Counterspell was there, \
             Counterspell at {counter_left}"
        )
    } else if route == R9lRouteV1::DirectLost {
        let exiles: Vec<(usize, ObjectId)> = (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Graveyard,
                    to: Zone::Exile,
                    ..
                }) if game.objects.get(*object).card_def == card("Gurmag Angler") => {
                    Some((at, *object))
                }
                _ => None,
            })
            .collect();
        let &[(exiled, angler)] = exiles.as_slice() else {
            return Err(format!("the Angler's exiles {exiles:?}"));
        };
        let angler_moves = r9e_moves_v1(game, angler, 0..history.len());
        let image_between = r9e_moves_v1(game, image, necromancy_entry..entry);
        if game.objects.get(angler).owner != caster
            || angler_moves != [exiled]
            || exiled <= necromancy_entry
            || exiled >= entry
            || !image_between.is_empty()
        {
            return Err(format!(
                "the Angler of {:?} exiled at {exiled}, its moves {angler_moves:?}; the Image's \
                 moves {image_between:?} between Necromancy's entry at {necromancy_entry} and \
                 its own at {entry}",
                game.objects.get(angler).owner
            ));
        }
        format!(
            "the Angler of {caster:?} exiled from its graveyard at {exiled}, its only move; the \
             Image unmoved from Necromancy's entry to its own"
        )
    } else if route == R9lRouteV1::CryptStifled {
        let kept = |name: &str| -> Vec<ObjectId> {
            game.objects
                .iter()
                .filter(|(_, live)| {
                    live.card_def == card(name)
                        && live.owner == caster
                        && live.zone == Zone::Graveyard
                })
                .map(|(id, _)| id)
                .collect()
        };
        let (anglers, crypts) = (kept("Gurmag Angler"), kept("Tormod's Crypt"));
        let stifle_casts = casts_of(card("Stifle"));
        let (&[angler], &[crypt], &[(stifle_at, stifle)]) = (
            anglers.as_slice(),
            crypts.as_slice(),
            stifle_casts.as_slice(),
        ) else {
            return Err(format!(
                "the Anglers {anglers:?} and Crypts {crypts:?} in the graveyard of {caster:?}, \
                 the casts of Stifle {stifle_casts:?}"
            ));
        };
        let angler_moves = r9e_moves_v1(game, angler, 0..history.len());
        let crypt_moves = r9e_moves_v1(game, crypt, necromancy_entry..entry);
        let stifle_moves = r9e_moves_v1(game, stifle.spell, stifle_at..history.len());
        let image_between = r9e_moves_v1(game, image, necromancy_entry..entry);
        let (&[sacrificed], Some(&stifle_left)) = (crypt_moves.as_slice(), stifle_moves.first())
        else {
            return Err(format!(
                "the Crypt's moves {crypt_moves:?} from Necromancy's entry at {necromancy_entry} \
                 to the Image's at {entry}, Stifle's moves {stifle_moves:?}"
            ));
        };
        if !angler_moves.is_empty()
            || !moved(crypt, sacrificed, Zone::Battlefield, Zone::Graveyard)
            || !matches!(
                history.get(sacrificed),
                Some(CommittedEvent::ZoneChange { controller_before, .. }) if *controller_before == caster
            )
            || stifle.controller != owner
            || sacrificed >= stifle_at
            || stifle_left >= entry
            || !moved(stifle.spell, stifle_left, Zone::Stack, Zone::Graveyard)
            || !image_between.is_empty()
        {
            return Err(format!(
                "the Angler's moves {angler_moves:?}; the Crypt's move at {sacrificed}; Stifle \
                 cast at {stifle_at} by {:?}, its moves {stifle_moves:?}; the Image's moves \
                 {image_between:?} before its entry at {entry}",
                stifle.controller
            ));
        }
        casts_expected.extend([stifle_at, stifle_at + 1]);
        format!(
            "the Crypt of {caster:?} sacrificed at {sacrificed}; Stifle cast at {stifle_at} by \
             {owner:?}, off the stack at {stifle_left}; the Angler never moved and the Image \
             unmoved from Necromancy's entry to its own"
        )
    } else if let Some(hollow_entry) = welded_entry {
        let (Some(welder), Some(stone), Some(hollow)) = (
            r9g_named_v1(game, "Goblin Welder", actor),
            r9g_named_v1(game, "Mind Stone", owner),
            r9g_named_v1(game, "Hollow One", owner),
        ) else {
            return Err("the Welder, Mind Stone or Hollow One is missing".into());
        };
        let within = |test: &dyn Fn(&CommittedEvent) -> bool| -> Vec<usize> {
            (necromancy_entry + 1..entry)
                .filter(|&at| history.get(at).is_some_and(test))
                .collect()
        };
        let welded_list = within(&|event| {
            matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                if publication.source.source == welder
                    && publication.source.controller == actor
                    && publication.targets == [Target::Object(stone), Target::Object(hollow)])
        });
        let &[welded] = welded_list.as_slice() else {
            return Err(format!(
                "the Welder's publications naming Mind Stone and Hollow One {welded_list:?}"
            ));
        };
        let tapped =
            within(&|event| matches!(event, CommittedEvent::Tap { object } if *object == welder));
        let sacrificed = within(&|event| {
            matches!(event, CommittedEvent::Sacrificed { object, controller_before, .. }
                if *object == stone && *controller_before == owner)
        });
        let stone_moves = r9e_moves_v1(game, stone, necromancy_entry + 1..entry);
        let hollow_moves = r9e_moves_v1(game, hollow, 0..history.len());
        let image_between = r9e_moves_v1(game, image, necromancy_entry..entry);
        if tapped.len() != 1
            || tapped[0] > welded
            || sacrificed.len() != 1
            || sacrificed[0] < welded
            || !matches!(stone_moves.as_slice(), &[at] if at > welded
                && moved(stone, at, Zone::Battlefield, Zone::Graveyard))
            || hollow_moves != [hollow_entry]
            || hollow_entry <= welded
            || !image_between.is_empty()
        {
            return Err(format!(
                "the Welder's taps {tapped:?} and publication at {welded}; Mind Stone \
                 sacrificed {sacrificed:?} and moved {stone_moves:?}; Hollow One's moves \
                 {hollow_moves:?}; the Image's moves {image_between:?} between Necromancy's entry \
                 at {necromancy_entry} and its own at {entry}"
            ));
        }
        publications_expected.push(welded);
        format!(
            "the Welder of {actor:?} tapped at {} and published at {welded} naming Mind Stone \
             and Hollow One; Mind Stone of {owner:?} sacrificed at {} and moved at {}, Hollow \
             One returned at {hollow_entry}, its only move; the Image unmoved from \
             Necromancy's entry to its own; no Necromancy record today",
            tapped[0], sacrificed[0], stone_moves[0]
        )
    } else {
        "no answer".to_string()
    };
    let find = |range: std::ops::Range<usize>, test: &dyn Fn(&CommittedEvent) -> bool| {
        range
            .filter(|&at| history.get(at).is_some_and(test))
            .collect::<Vec<usize>>()
    };
    let casts = find(start + 1..entry, &|event| {
        matches!(
            event,
            CommittedEvent::PublishedCastIdentityV1 { .. } | CommittedEvent::SpellCast { .. }
        )
    });
    let publications = find(start + 1..entry, &|event| {
        matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { .. })
    });
    let boundaries = find(
        necromancy_at..entry,
        &crate::copy_entry_v1::is_step_boundary,
    );
    if casts != casts_expected || publications != publications_expected || !boundaries.is_empty() {
        return Err(format!(
            "casts {casts:?} (expected {casts_expected:?}), publications {publications:?}, step \
             boundaries {boundaries:?} before the Image's entry at {entry}"
        ));
    }
    let image_moves = r9e_moves_v1(game, image, entry + 1..history.len());
    let necromancy_moves = r9e_moves_v1(game, necromancy, entry + 1..history.len());
    let under_caster = |first: Option<&usize>| {
        first.is_some_and(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::ZoneChange {
                    from: Zone::Battlefield,
                    to: Zone::Graveyard,
                    controller_before,
                    ..
                }) if *controller_before == caster
            )
        })
    };
    if !under_caster(image_moves.first())
        || !under_caster(necromancy_moves.first())
        || live.zone != Zone::Graveyard
    {
        return Err(format!(
            "after the Image's entry at {entry}, the Image's moves {image_moves:?} and \
             Necromancy's {necromancy_moves:?}, neither first from the battlefield to the \
             graveyard under {caster:?}; today the Image {:?}",
            live.zone
        ));
    }
    if route == R9lRouteV1::Welded {
        let records: Vec<_> = game
            .eternal_v1
            .as_ref()
            .map_or(Vec::new(), |eternal| eternal.c5c.necromancies.clone())
            .into_iter()
            .filter(|(aura, _)| aura.object == necromancy)
            .collect();
        if necromancy_moves[0] >= image_moves[0] || !records.is_empty() {
            return Err(format!(
                "Necromancy's first move after the Image's entry at {}, the Image's at {}; the \
                 records of Necromancy's today {records:?}",
                necromancy_moves[0], image_moves[0]
            ));
        }
    }
    let receipts = token_receipts_v1(game);
    let &[(receipt_at, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let producer = &token_receipt_json_v1(game, paid)["producer"];
    let paid_in_place = if returning {
        created > entry
    } else {
        created < necromancy_at
    };
    if !paid_in_place
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || game.objects.get(paid).owner != actor
        || producer["controller"] != serde_json::to_value(actor).unwrap()
        || producer["card_def"].as_u64() != Some(u64::from(card("Springheart Nantuko")))
    {
        return Err(format!(
            "the paid copy {paid:?} created at {created}, its receipt at {receipt_at} with the \
             producer {producer}"
        ));
    }
    let names: Vec<String> = (start + 1..entry)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    Ok((
        necromancy_at,
        format!(
            "{animated}; Necromancy cast at {necromancy_at} by {caster:?}, onto the battlefield \
             at {necromancy_entry}; {answer}; rows to the Image's entry at {entry} {names:?}; \
             the Image from the graveyard of {owner:?}, its owner, its moves since \
             {image_moves:?} and Necromancy's {necromancy_moves:?} from the battlefield under \
             {caster:?}; the paid Elves copy {paid:?} created at {created}, receipt at \
             {receipt_at}; today the Image {:?} at generation {}, owner {:?}; battlefield \
             entries {shape:?}",
            live.zone, live.zone_change_count, live.owner
        ),
    ))
}

/// Rulings 1369-1381: the verdicts of one R9L game (`returning`, `route`),
/// labelled `name`, played on to the actor's next main phase.
/// - Facts: `r9l_facts_v1`, one diagnostic verdict that never stops the
///   test.
/// - 1: the Metamorph copying the actor's one paid copy holds.
/// - 2 (refused): an unexplained Green Insect token for the actor.
/// - 3 (refused), in the returning games only: Necromancy's published cast
///   replaced by an unrelated row: nothing then shows that Necromancy made
///   the return, and the owner's control of the graveyard stands.
/// - 4 (held): Necromancy's published cast rewritten unchanged.
/// - 5 (refused), in the `Welded` game only: the Welder's publication
///   naming Mind Stone twice: no return slot then accounts for Hollow One's
///   return, so it could be this trigger's (rulings 1426-1436).
fn r9l_verdicts_v1(returning: bool, route: R9lRouteV1, name: &str, what: &str) {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (settled, objects) = r9l_game_v1(actor, returning, route);
    let next_main = settled.and_then(|game| {
        continued_v1(&game, |state| {
            let turn = state.turn;
            run_until_v1(
                state,
                |state, decision| {
                    state.active_player == actor
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
            Ok(())
        })
    });
    let (position, line) = match &next_main {
        Ok(game) => match r9l_facts_v1(game, actor, returning, route, objects) {
            Ok((position, summary)) => (Some(position), format!("ok {name} facts: {summary}")),
            Err(differs) => (None, format!("WRONG {name} facts: facts differ: {differs}")),
        },
        Err(reason) => (None, format!("WRONG {name} facts: not reached: {reason}")),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_main.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        &format!("{name} 1: {what}, the Metamorph copying the actor's paid copy"),
        &finished,
        &[],
    );
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    let stone_twice: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let history = &game.engine.event_history;
        let welder = crate::card_def::card_id_by_name("Goblin Welder");
        let welded = (0..history.len())
            .find(|&at| {
                matches!(
                    history.get(at),
                    Some(CommittedEvent::CopyProducerAbilityPublishedV1 { publication })
                        if Some(publication.source.card_def) == welder
                )
            })
            .expect("the Welder's publication");
        with_history_row_v1(game, welded, |row| {
            let targets = &mut row["CopyProducerAbilityPublishedV1"]["publication"]["targets"];
            targets[1] = targets[0].clone();
        })
    };
    let labels = [
        format!("{name} 2: an unexplained Green Insect token for the actor"),
        format!("{name} 3: Necromancy's published cast replaced by an unrelated row"),
        format!("{name} 4: Necromancy's published cast rewritten unchanged"),
        format!(
            "{name} 5: the Welder's publication naming Mind Stone twice, Hollow One's return \
             in no return slot"
        ),
    ];
    let mut edits: Vec<R9eEditV1<'_>> = vec![(labels[0].as_str(), unexplained, true)];
    if returning {
        edits.push((labels[1].as_str(), unrelated, true));
    }
    edits.push((labels[2].as_str(), unchanged, false));
    if route == R9lRouteV1::Welded {
        edits.push((labels[3].as_str(), stone_twice, true));
    }
    r9e_edit_verdicts_v1(&mut wrong, &finished, position, &edits);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1369-1381, case 1: the opponent casts Animate Dead on its own
/// Image; the actor's Necromancy targets that Image, the opponent's Stifle
/// targets the trigger and the actor's Counterspell counters the Stifle.
/// The actor's Necromancy returns the opponent's Image as its land, its
/// only landfall, which pays for the copy of the Elves (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9l_eternal_countered_stifle_returning_opponents_image() {
    r9l_verdicts_v1(
        true,
        R9lRouteV1::Countered,
        "countered stifle returning, the opponent's image",
        "the actor's Counterspell countered the opponent's Stifle and the actor's Necromancy \
         returned the opponent's Image as the actor's land while the opponent's Animate Dead \
         waited, the actor's next turn",
    );
}

/// Rulings 1369-1381, case 2: the actor, after one Forest landfall paid
/// copy, casts Animate Dead on its own Image; the opponent's Necromancy
/// targets that Image, the actor's Stifle targets the trigger and the
/// opponent's Counterspell counters the Stifle. The opponent's Necromancy
/// returns the actor's Image under the opponent; the actor's only landfall
/// is its Forest (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9l_eternal_countered_stifle_opposing_actors_image() {
    r9l_verdicts_v1(
        false,
        R9lRouteV1::Countered,
        "countered stifle opposing, the actor's image",
        "the opponent's Counterspell countered the actor's Stifle and the opponent's Necromancy \
         returned the actor's Image while the actor's Animate Dead waited, the actor's next turn",
    );
}

/// Rulings 1369-1381, case 1 with no counter: as the countered case, with
/// no Stifle and no Counterspell (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9l_eternal_waiting_returning_opponents_image() {
    r9l_verdicts_v1(
        true,
        R9lRouteV1::Waiting,
        "waiting returning, the opponent's image",
        "the actor's Necromancy returned the opponent's Image as the actor's land while the \
         opponent's Animate Dead waited, the actor's next turn",
    );
}

/// Rulings 1369-1381, case 2 with no counter: as the countered case, with
/// no Stifle and no Counterspell (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9l_eternal_waiting_opposing_actors_image() {
    r9l_verdicts_v1(
        false,
        R9lRouteV1::Waiting,
        "waiting opposing, the actor's image",
        "the opponent's Necromancy returned the actor's Image while the actor's Animate Dead \
         waited, the actor's next turn",
    );
}

/// Rulings 1369-1381, case 1 with no Animate Dead: the actor animates Tar
/// Pit and casts Necromancy, which returns the opponent's Image as the
/// actor's land, its only landfall (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9l_eternal_direct_returning_opponents_image() {
    r9l_verdicts_v1(
        true,
        R9lRouteV1::Direct,
        "direct returning, the opponent's image",
        "the actor's Necromancy returned the opponent's Image as the actor's land, the actor's \
         next turn",
    );
}

/// Rulings 1369-1381, case 2 with no Animate Dead: after the actor's one
/// Forest landfall paid copy, the opponent casts Necromancy on its turn,
/// the actor animates Tar Pit in response, and Necromancy returns the
/// actor's Image under the opponent (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9l_eternal_direct_opposing_actors_image() {
    r9l_verdicts_v1(
        false,
        R9lRouteV1::Direct,
        "direct opposing, the actor's image",
        "the opponent's Necromancy returned the actor's Image, the actor's next turn",
    );
}

/// Rulings 1383-1393, the direct returning game with an unrelated loss: the
/// actor animates Tar Pit and casts Necromancy, aims its trigger at the
/// opponent's Image, and exiles its own graveyard, a Gurmag Angler in it,
/// with Tormod's Crypt. Necromancy returns the Image as the actor's land,
/// its only landfall, which pays for the copy of the Elves
/// (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9m_eternal_direct_lost_returning_opponents_image() {
    r9l_verdicts_v1(
        true,
        R9lRouteV1::DirectLost,
        "direct lost returning, the opponent's image",
        "the actor's Tormod's Crypt exiled its own Angler and the actor's Necromancy returned the \
         opponent's Image as the actor's land, the actor's next turn",
    );
}

/// Rulings 1383-1393, the inverse: after the actor's one Forest landfall
/// paid copy, the opponent casts Necromancy on its turn, the actor animates
/// Tar Pit in response, the opponent aims the trigger at the actor's Image
/// and exiles its own graveyard, a Gurmag Angler in it, with Tormod's Crypt.
/// Necromancy returns the actor's Image under the opponent
/// (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9m_eternal_direct_lost_opposing_actors_image() {
    r9l_verdicts_v1(
        false,
        R9lRouteV1::DirectLost,
        "direct lost opposing, the actor's image",
        "the opponent's Tormod's Crypt exiled its own Angler and the opponent's Necromancy \
         returned the actor's Image, the actor's next turn",
    );
}

/// Rulings 1394-1405, the direct returning game with a countered loss: as
/// `flat_v9_round9m_eternal_direct_lost_returning_opponents_image`, but the
/// opponent's Stifle counters the actor's Tormod's Crypt ability, so the
/// Crypt is sacrificed and the Angler stays. Necromancy returns the Image as
/// the actor's land, its only landfall, which pays for the copy of the Elves
/// (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9n_eternal_crypt_stifled_returning_opponents_image() {
    r9l_verdicts_v1(
        true,
        R9lRouteV1::CryptStifled,
        "crypt stifled returning, the opponent's image",
        "the opponent's Stifle countered the actor's Tormod's Crypt and the actor's Necromancy \
         returned the opponent's Image as the actor's land, the actor's next turn",
    );
}

/// Rulings 1394-1405, the inverse: as
/// `flat_v9_round9m_eternal_direct_lost_opposing_actors_image`, but the
/// actor's Stifle counters the opponent's Tormod's Crypt ability, so the
/// Angler stays. Necromancy returns the actor's Image under the opponent
/// (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9n_eternal_crypt_stifled_opposing_actors_image() {
    r9l_verdicts_v1(
        false,
        R9lRouteV1::CryptStifled,
        "crypt stifled opposing, the actor's image",
        "the actor's Stifle countered the opponent's Tormod's Crypt and the opponent's Necromancy \
         returned the actor's Image, the actor's next turn",
    );
}

/// Rulings 1406-1425: what happens in an R9O game while Necromancy's
/// trigger waits, aimed at the Arbor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R9oAnswerV1 {
    /// The caster's Tormod's Crypt exiles the caster's own graveyard, an
    /// unrelated Gurmag Angler in it (rulings 1406-1415).
    Crypt,
    /// At `actor`'s priority, its Goblin Welder exchanges the opponent's Mind
    /// Stone for the Hollow One in the opponent's graveyard, the return of a
    /// different creature card (rulings 1416-1425, the R9G action).
    Welder,
}

/// Rulings 1406-1415: an R9O game played by actual actions in `actor`'s
/// game with Springheart Nantuko bestowed on its Llanowar Elves, to idle
/// after Necromancy's live return of a Dryad Arbor. Necromancy's caster is
/// `actor` when `returning` (on its turn, floating {1}{G} for its Springheart
/// payment, the Arbor then its only landfall) and the opponent otherwise (on
/// the opponent's next turn, after `actor`'s one Forest landfall paid copy).
/// The Arbor lies in the other player's graveyard, its owner's. Necromancy
/// is cast at sorcery speed, so it is never sacrificed at cleanup; with its
/// trigger aimed at the Arbor, `answer` takes place by actual actions. The
/// Arbor, a creature, enters under the caster with Necromancy attached.
///
/// Returns the game, or why there is none, and the Arbor and Necromancy.
fn r9o_game_v1(
    actor: PlayerId,
    returning: bool,
    answer: R9oAnswerV1,
) -> (Result<GameState, String>, [ObjectId; 2]) {
    let opponent = actor.opponent();
    let caster = if returning { actor } else { opponent };
    let owner = caster.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let arbor = put(&mut state, owner, "Dryad Arbor", Zone::Graveyard);
    let necromancy = put(&mut state, caster, "Necromancy", Zone::Hand);
    let (crypt, welder) = match answer {
        R9oAnswerV1::Crypt => {
            put(&mut state, caster, "Gurmag Angler", Zone::Graveyard);
            let crypt = put(&mut state, caster, "Tormod's Crypt", Zone::Battlefield);
            (Some(crypt), None)
        }
        R9oAnswerV1::Welder => {
            let welder = put(&mut state, actor, "Goblin Welder", Zone::Battlefield);
            let stone = put(&mut state, opponent, "Mind Stone", Zone::Battlefield);
            let hollow = put(&mut state, opponent, "Hollow One", Zone::Graveyard);
            (None, Some([welder, stone, hollow]))
        }
    };
    let settled = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        if !returning {
            springheart_landfall_v1(state, actor, false);
            let turn = state.turn;
            run_until_v1(
                state,
                |state, decision| {
                    state.active_player == opponent
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
        }
        add_mana_v1(state, caster, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        cast_v1(state, necromancy, &[]);
        let aimed = std::cell::Cell::new(false);
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { .. })
                    && state.stack.iter().any(|item| {
                        item.source == necromancy
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
            },
            |_, decision| match decision {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } if *spell == necromancy && legal_targets.contains(&Target::Object(arbor)) => {
                    aimed.set(true);
                    Some(Action::ChooseTarget(Target::Object(arbor)))
                }
                _ => None,
            },
        );
        if !aimed.get() || state.objects.get(arbor).zone != Zone::Graveyard {
            return Err(format!(
                "setup: Necromancy's trigger aimed at the Arbor {}, the Arbor {:?}",
                aimed.get(),
                state.objects.get(arbor).zone
            ));
        }
        if let Some(crypt) = crypt {
            activate_v1(state, crypt, 0, &[Target::Player(caster)]);
        }
        if let Some([welder, stone, hollow]) = welder {
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                        && state.stack.iter().any(|item| {
                            item.source == necromancy
                                && item.kind == crate::state::StackItemKind::TriggeredAbility
                        })
                },
                |_, _| None,
            );
            activate_v1(
                state,
                welder,
                0,
                &[Target::Object(stone), Target::Object(hollow)],
            );
        }
        if returning {
            add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        }
        settle_choosing_v1(state, None);
        Ok(())
    });
    (settled, [arbor, necromancy])
}

/// Rulings 1406-1415: the facts of an R9O game (`r9o_game_v1`, played on to
/// the actor's next main phase), read from the actual history and the live
/// state: the position of Necromancy's published cast and a summary, or the
/// first fact that differs.
/// - The entry: every move onto the battlefield, in order: Nantuko from the
///   stack, in the opposing game the actor's Forest from its hand,
///   Necromancy from the stack under its caster, for the Welder the
///   opponent's Hollow One from its graveyard, and the Arbor from the
///   owner's graveyard, its controller before the move the owner, who still
///   owns it. No other entry, so no other return.
/// - The return: Necromancy's one published cast, by its caster, before its
///   entry; for the Crypt, the caster's Gurmag Angler's one move, from its
///   graveyard to exile, between Necromancy's entry and the Arbor's; for the
///   Welder, after Necromancy's entry its one tap and then its one
///   publication by the actor naming the opponent's Mind Stone and Hollow
///   One, then the opponent's sacrifice of Mind Stone and its one move, to
///   the graveyard, and Hollow One's entry, its only move; the Arbor unmoved
///   in its graveyard over that time; no cast, no other copy-producer
///   publication and no step boundary from Necromancy's entry (its cast, for
///   the boundaries) to the Arbor's.
/// - The live binding: the Arbor and Necromancy unmoved since their entries,
///   both on the battlefield under the caster; Necromancy attached to that
///   Arbor incarnation, which lists it among its attachments; and the
///   engine's Necromancy record (`eternal_cube_c5c_v1`, `necromancies`)
///   holding exactly that pair of incarnations.
/// - The payment: one paid copy of the Elves, the actor's, whose receipt
///   names an actor's Springheart Nantuko as its producer, created after the
///   Arbor's entry when returning and before Necromancy's cast otherwise.
fn r9o_facts_v1(
    game: &GameState,
    actor: PlayerId,
    returning: bool,
    answer: R9oAnswerV1,
    [arbor, necromancy]: [ObjectId; 2],
) -> Result<(usize, String), String> {
    let caster = if returning { actor } else { actor.opponent() };
    let owner = caster.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let entries: Vec<(usize, String, Zone, PlayerId)> = (0..history.len())
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                controller_before,
            }) => {
                let named = if *object == arbor {
                    "the Arbor".to_string()
                } else if *object == necromancy {
                    "Necromancy".to_string()
                } else {
                    game.objects.get(*object).name.clone()
                };
                Some((at, named, *from, *controller_before))
            }
            _ => None,
        })
        .collect();
    let shape: Vec<(String, Zone, PlayerId)> = entries
        .iter()
        .map(|(_, named, from, before)| (named.clone(), *from, *before))
        .collect();
    let mut expected = vec![("Springheart Nantuko".to_string(), Zone::Stack, actor)];
    if !returning {
        expected.push(("Forest".to_string(), Zone::Hand, actor));
    }
    expected.push(("Necromancy".to_string(), Zone::Stack, caster));
    if answer == R9oAnswerV1::Welder {
        expected.push(("Hollow One".to_string(), Zone::Graveyard, actor.opponent()));
    }
    expected.push(("the Arbor".to_string(), Zone::Graveyard, owner));
    let arbor_live = game.objects.get(arbor);
    let necromancy_live = game.objects.get(necromancy);
    if shape != expected || arbor_live.owner != owner {
        return Err(format!(
            "the battlefield entries {entries:?}, the Arbor's owner {:?}",
            arbor_live.owner
        ));
    }
    let entry = entries[entries.len() - 1].0;
    let welded_entry = (answer == R9oAnswerV1::Welder).then(|| entries[entries.len() - 2].0);
    let necromancy_entry = entries[entries.len() - 2 - usize::from(welded_entry.is_some())].0;
    let necromancy_casts: Vec<(usize, crate::cast_identity_v1::ReceiptV1)> = (0..history.len())
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if receipt.spell == necromancy =>
            {
                Some((at, *receipt))
            }
            _ => None,
        })
        .collect();
    let &[(necromancy_at, cast)] = necromancy_casts.as_slice() else {
        return Err(format!(
            "the published casts of Necromancy {necromancy_casts:?}"
        ));
    };
    if cast.controller != caster || necromancy_at >= necromancy_entry {
        return Err(format!(
            "Necromancy cast at {necromancy_at} by {:?}, its entry at {necromancy_entry}",
            cast.controller
        ));
    }
    let find = |range: std::ops::Range<usize>, test: &dyn Fn(&CommittedEvent) -> bool| {
        range
            .filter(|&at| history.get(at).is_some_and(test))
            .collect::<Vec<usize>>()
    };
    let arbor_between = r9e_moves_v1(game, arbor, necromancy_entry..entry);
    let (answered, published) = if let Some(hollow_entry) = welded_entry {
        let opponent = actor.opponent();
        let (Some(welder), Some(stone), Some(hollow)) = (
            r9g_named_v1(game, "Goblin Welder", actor),
            r9g_named_v1(game, "Mind Stone", opponent),
            r9g_named_v1(game, "Hollow One", opponent),
        ) else {
            return Err("the Welder, Mind Stone or Hollow One is missing".into());
        };
        let welded_list = find(necromancy_entry + 1..entry, &|event| {
            matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                if publication.source.source == welder
                    && publication.source.controller == actor
                    && publication.targets == [Target::Object(stone), Target::Object(hollow)])
        });
        let &[welded] = welded_list.as_slice() else {
            return Err(format!(
                "the Welder's publications naming Mind Stone and Hollow One {welded_list:?}"
            ));
        };
        let tapped = find(
            necromancy_entry + 1..entry,
            &|event| matches!(event, CommittedEvent::Tap { object } if *object == welder),
        );
        let sacrificed = find(welded + 1..entry, &|event| {
            matches!(event, CommittedEvent::Sacrificed { object, controller_before, .. }
                if *object == stone && *controller_before == opponent)
        });
        let stone_moves = r9e_moves_v1(game, stone, necromancy_entry + 1..entry);
        let hollow_moves = r9e_moves_v1(game, hollow, 0..history.len());
        let exchanged = matches!(stone_moves.as_slice(), &[at] if at > welded && matches!(
            history.get(at),
            Some(CommittedEvent::ZoneChange { from: Zone::Battlefield, to: Zone::Graveyard, .. })
        ));
        if tapped.len() != 1
            || tapped[0] > welded
            || sacrificed.len() != 1
            || !exchanged
            || hollow_moves != [hollow_entry]
            || hollow_entry <= welded
            || !arbor_between.is_empty()
        {
            return Err(format!(
                "the Welder's taps {tapped:?} and publication at {welded}; Mind Stone \
                 sacrificed {sacrificed:?} and moved {stone_moves:?}; Hollow One's moves \
                 {hollow_moves:?}; the Arbor's moves {arbor_between:?} between Necromancy's \
                 entry at {necromancy_entry} and its own at {entry}"
            ));
        }
        (
            format!(
                "the Welder of {actor:?} published at {welded}, Mind Stone of {opponent:?} \
                 sacrificed at {}, Hollow One returned at {hollow_entry}",
                sacrificed[0]
            ),
            vec![welded],
        )
    } else {
        let exiles: Vec<(usize, ObjectId)> = (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Graveyard,
                    to: Zone::Exile,
                    ..
                }) if game.objects.get(*object).card_def == card("Gurmag Angler") => {
                    Some((at, *object))
                }
                _ => None,
            })
            .collect();
        let &[(exiled, angler)] = exiles.as_slice() else {
            return Err(format!("the Angler's exiles {exiles:?}"));
        };
        let angler_moves = r9e_moves_v1(game, angler, 0..history.len());
        if game.objects.get(angler).owner != caster
            || angler_moves != [exiled]
            || exiled <= necromancy_entry
            || exiled >= entry
            || !arbor_between.is_empty()
        {
            return Err(format!(
                "the Angler of {:?} exiled at {exiled}, its moves {angler_moves:?}; the Arbor's \
                 moves {arbor_between:?} between Necromancy's entry at {necromancy_entry} and \
                 its own at {entry}",
                game.objects.get(angler).owner
            ));
        }
        (
            format!("the Angler of {caster:?} exiled at {exiled}"),
            Vec::new(),
        )
    };
    let casts = find(necromancy_entry + 1..entry, &|event| {
        matches!(
            event,
            CommittedEvent::PublishedCastIdentityV1 { .. } | CommittedEvent::SpellCast { .. }
        )
    });
    let publications = find(necromancy_entry + 1..entry, &|event| {
        matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { .. })
    });
    let boundaries = find(
        necromancy_at..entry,
        &crate::copy_entry_v1::is_step_boundary,
    );
    if !casts.is_empty() || publications != published || !boundaries.is_empty() {
        return Err(format!(
            "casts {casts:?}, publications {publications:?}, step boundaries {boundaries:?} \
             before the Arbor's entry at {entry}"
        ));
    }
    let arbor_since = r9e_moves_v1(game, arbor, entry + 1..history.len());
    let necromancy_since = r9e_moves_v1(game, necromancy, necromancy_entry + 1..history.len());
    let aura = crate::state::ObjectLinkV4 {
        object: necromancy,
        zone_change_count: necromancy_live.zone_change_count,
    };
    let host = crate::state::ObjectLinkV4 {
        object: arbor,
        zone_change_count: arbor_live.zone_change_count,
    };
    let pairs = game
        .eternal_v1
        .as_ref()
        .map_or(Vec::new(), |eternal| eternal.c5c.necromancies.clone());
    if arbor_live.zone != Zone::Battlefield
        || necromancy_live.zone != Zone::Battlefield
        || !arbor_since.is_empty()
        || !necromancy_since.is_empty()
        || arbor_live.controller != caster
        || necromancy_live.controller != caster
        || necromancy_live.v4.attached_to != Some(host)
        || !arbor_live.attachments.contains(&necromancy)
        || !pairs.contains(&(aura, Some(host)))
    {
        return Err(format!(
            "the Arbor {:?} under {:?}, its moves since its entry {arbor_since:?}, its \
             attachments {:?}; Necromancy {:?} under {:?}, its moves since its entry \
             {necromancy_since:?}, attached to {:?}; the Necromancy records {pairs:?}",
            arbor_live.zone,
            arbor_live.controller,
            arbor_live.attachments,
            necromancy_live.zone,
            necromancy_live.controller,
            necromancy_live.v4.attached_to
        ));
    }
    let receipts = token_receipts_v1(game);
    let &[(receipt_at, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let producer = &token_receipt_json_v1(game, paid)["producer"];
    let paid_in_place = if returning {
        created > entry
    } else {
        created < necromancy_at
    };
    if !paid_in_place
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || game.objects.get(paid).owner != actor
        || producer["controller"] != serde_json::to_value(actor).unwrap()
        || producer["card_def"].as_u64() != Some(u64::from(card("Springheart Nantuko")))
    {
        return Err(format!(
            "the paid copy {paid:?} created at {created}, its receipt at {receipt_at} with the \
             producer {producer}"
        ));
    }
    Ok((
        necromancy_at,
        format!(
            "Necromancy cast at {necromancy_at} by {caster:?}, onto the battlefield at \
             {necromancy_entry}; {answered}; the Arbor from the \
             graveyard of {owner:?} at {entry}; today the Arbor and Necromancy on the \
             battlefield under {caster:?}, attached, recorded as the pair {aura:?} and {host:?}; \
             the paid Elves copy {paid:?} created at {created}, receipt at {receipt_at}; \
             battlefield entries {shape:?}"
        ),
    ))
}

/// Rulings 1406-1415: the verdicts of one R9O game (`returning`, `answer`),
/// labelled `name`, played on to the actor's next main phase.
/// - Facts: `r9o_facts_v1`, one diagnostic verdict that never stops the
///   test.
/// - 1: the Metamorph copying the actor's one paid copy holds.
/// - 2 (refused): an unexplained Green Insect token for the actor.
fn r9o_verdicts_v1(returning: bool, answer: R9oAnswerV1, name: &str, what: &str) {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (settled, objects) = r9o_game_v1(actor, returning, answer);
    let next_main = settled.and_then(|game| {
        continued_v1(&game, |state| {
            let turn = state.turn;
            run_until_v1(
                state,
                |state, decision| {
                    state.active_player == actor
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
            Ok(())
        })
    });
    let (position, line) = match &next_main {
        Ok(game) => match r9o_facts_v1(game, actor, returning, answer, objects) {
            Ok((position, summary)) => (Some(position), format!("ok {name} facts: {summary}")),
            Err(differs) => (None, format!("WRONG {name} facts: facts differ: {differs}")),
        },
        Err(reason) => (None, format!("WRONG {name} facts: not reached: {reason}")),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = next_main.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        &format!("{name} 1: {what}, the Metamorph copying the actor's paid copy"),
        &finished,
        &[],
    );
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let label = format!("{name} 2: an unexplained Green Insect token for the actor");
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        position,
        &[(label.as_str(), unexplained, true)],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1406-1415, the live witness: after the actor's one Forest
/// landfall paid copy, the opponent casts Necromancy on its turn, aims its
/// trigger at the actor's Dryad Arbor and exiles its own graveyard, a Gurmag
/// Angler in it, with Tormod's Crypt. Necromancy returns the Arbor under the
/// opponent and stays attached to it, both on the battlefield on the actor's
/// next turn (`r9o_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9o_eternal_live_arbor_opposing_actors_arbor() {
    r9o_verdicts_v1(
        false,
        R9oAnswerV1::Crypt,
        "live arbor opposing, the actor's arbor",
        "the opponent's Tormod's Crypt exiled its own Angler and the opponent's Necromancy \
         returned the actor's Dryad Arbor, still attached to it, the actor's next turn",
    );
}

/// Rulings 1406-1415, the converse genuine return: the actor casts
/// Necromancy, aims its trigger at the opponent's Dryad Arbor and exiles its
/// own graveyard, a Gurmag Angler in it, with Tormod's Crypt. Necromancy
/// returns the Arbor as the actor's land, its only landfall, which pays for
/// the copy of the Elves, and stays attached to it (`r9o_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9o_eternal_live_arbor_returning_opponents_arbor() {
    r9o_verdicts_v1(
        true,
        R9oAnswerV1::Crypt,
        "live arbor returning, the opponent's arbor",
        "the actor's Tormod's Crypt exiled its own Angler and the actor's Necromancy returned \
         the opponent's Dryad Arbor as the actor's land, still attached to it, the actor's next \
         turn",
    );
}

/// Rulings 1416-1425, an intervening return of a different card: as
/// `flat_v9_round9o_eternal_live_arbor_opposing_actors_arbor` with no Crypt.
/// While the opponent's Necromancy trigger waits, aimed at the actor's Dryad
/// Arbor, the actor's Goblin Welder exchanges the opponent's Mind Stone for
/// the Hollow One in the opponent's graveyard; Necromancy then returns the
/// Arbor under the opponent and stays attached to it (`r9o_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round9p_eternal_welded_return_opposing_actors_arbor() {
    r9o_verdicts_v1(
        false,
        R9oAnswerV1::Welder,
        "welded return opposing, the actor's arbor",
        "the actor's Goblin Welder returned the opponent's Hollow One and the opponent's \
         Necromancy returned the actor's Dryad Arbor, still attached to it, the actor's next turn",
    );
}

/// Rulings 1426-1436, finding 2: as
/// `flat_v9_round9l_eternal_direct_returning_opponents_image`, and while
/// the actor's Necromancy trigger waits, aimed at the opponent's Image, the
/// actor's Goblin Welder exchanges the opponent's Mind Stone for the Hollow
/// One in the opponent's graveyard (the R9P action). Necromancy then returns
/// the Image as the actor's land, its only landfall, which pays for the copy
/// of the Elves; Necromancy falls off that land and its leave trigger has
/// the actor sacrifice the Image, so no Necromancy record remains
/// (`r9l_verdicts_v1`).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round10a_eternal_welded_direct_returning_opponents_image() {
    r9l_verdicts_v1(
        true,
        R9lRouteV1::Welded,
        "welded direct returning, the opponent's image",
        "the actor's Goblin Welder returned the opponent's Hollow One and the actor's Necromancy \
         returned the opponent's Image as the actor's land, the actor's next turn",
    );
}

/// Rulings 1426-1436, finding 1: `actor` bestows Springheart Nantuko on its
/// Llanowar Elves and reanimates the opponent's Dryad Arbor, a creature card
/// of mana value zero, so Reanimate writes no life loss
/// (`eternal_legacy_e7a_v1` `ReanimateV1` loses life only when it is
/// positive). The Arbor enters under `actor`'s control, a land: `actor`'s
/// landfall pays for the copy of the Elves. Lightning Bolt from `actor` then
/// kills the Arbor, back to its owner's graveyard. Returns the game, or why
/// there is none, and the Arbor.
fn r10a_reanimated_arbor_v1(
    actor: PlayerId,
    origin: Zone,
    respond: bool,
) -> (Result<GameState, String>, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let arbor = put(&mut state, opponent, "Dryad Arbor", Zone::Graveyard);
    let departed = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        let reanimate = put(state, actor, "Reanimate", origin);
        if origin == Zone::Graveyard {
            let mage = put(state, actor, "Snapcaster Mage", Zone::Hand);
            add_mana_v1(state, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
            cast_v1(state, mage, &[]);
            settle_choosing_v1(state, Some(reanimate));
            assert!(crate::eternal_lurrus_v1::flashback_granted(
                state,
                reanimate,
                state.objects.get(reanimate).zone_change_count
            ));
        }
        add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
        cast_v1(state, reanimate, &[Target::Object(arbor)]);
        if respond {
            let ritual = put(state, actor, "Dark Ritual", Zone::Hand);
            add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
            run_until_v1(
                state,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                        && state
                            .stack
                            .last()
                            .is_some_and(|item| item.source == reanimate)
                },
                |_, _| None,
            );
            cast_v1(state, ritual, &[]);
        }
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        settle_choosing_v1(state, None);
        let live = state.objects.get(arbor);
        if live.zone != Zone::Battlefield || live.controller != actor {
            return Err(format!(
                "setup: the Arbor {:?} under {:?} after Reanimate",
                live.zone, live.controller
            ));
        }
        let bolt = put(state, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::R, 1)]);
        cast_v1(state, bolt, &[Target::Object(arbor)]);
        settle_choosing_v1(state, None);
        let live = state.objects.get(arbor);
        if live.zone != Zone::Graveyard || live.controller != opponent {
            return Err(format!(
                "setup: the Arbor {:?} under {:?} after Lightning Bolt",
                live.zone, live.controller
            ));
        }
        Ok(())
    });
    (departed, arbor)
}

/// Rulings 1426-1436, finding 1: the facts of the reanimated Arbor game
/// (`r10a_reanimated_arbor_v1`), read from the actual history: the positions
/// of Reanimate's published cast and of its move off the stack (the rows the
/// edits use) and a summary, or the first fact that differs.
/// - The printing: the Arbor's is Dryad Arbor, a creature card of mana value
///   zero.
/// - The entry: every move onto the battlefield, in order: Nantuko from the
///   stack (its bestow) and the Arbor from the opponent's graveyard, its
///   controller before the move the opponent, who still owns it.
/// - The return: Reanimate's one published cast, by the actor, before the
///   entry, and no `Targeted` row before the entry naming the Arbor or of
///   that cast's identity; no move of the spell from its cast to the entry,
///   and its next move after the entry from the stack to the graveyard; from
///   the cast to that move no other cast, publication, entry or move off the
///   stack (`r9e_interferes_v1`; the spell's own `SpellCast` aside), and no
///   life loss at all.
/// - The departure: one paid copy of the Elves, the actor's, whose receipt
///   names an actor's Springheart Nantuko as its producer, created after
///   that move; Lightning Bolt's one published cast, by the actor, after
///   that creation; the Arbor's one move after its entry, after that cast,
///   from the battlefield to the graveyard under the actor; today in its
///   owner's graveyard under its owner.
fn r10a_arbor_facts_v1(
    game: &GameState,
    actor: PlayerId,
    arbor: ObjectId,
) -> Result<(usize, usize, String), String> {
    let opponent = actor.opponent();
    let history = &game.engine.event_history;
    let card = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let live = game.objects.get(arbor);
    let printing = &crate::card_def::CARD_DEFS[usize::from(live.card_def)];
    if live.card_def != card("Dryad Arbor")
        || printing.mana_value != 0
        || !printing.has_type(crate::card_def::CardType::Creature)
    {
        return Err(format!(
            "the Arbor's printing {}, mana value {}",
            printing.name, printing.mana_value
        ));
    }
    let entries: Vec<(usize, String, Zone, PlayerId)> = (0..history.len())
        .filter_map(|at| match history.get(at) {
            Some(CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                controller_before,
            }) => {
                let named = if *object == arbor {
                    "the Arbor".to_string()
                } else {
                    game.objects.get(*object).name.clone()
                };
                Some((at, named, *from, *controller_before))
            }
            _ => None,
        })
        .collect();
    let shape: Vec<(String, Zone, PlayerId)> = entries
        .iter()
        .map(|(_, named, from, before)| (named.clone(), *from, *before))
        .collect();
    let expected = vec![
        ("Springheart Nantuko".to_string(), Zone::Stack, actor),
        ("the Arbor".to_string(), Zone::Graveyard, opponent),
    ];
    if shape != expected || live.owner != opponent {
        return Err(format!(
            "the battlefield entries {entries:?}, the Arbor's owner {:?}",
            live.owner
        ));
    }
    let entry = entries[1].0;
    let casts_of = |name: &str| -> Vec<(usize, crate::cast_identity_v1::ReceiptV1)> {
        (0..history.len())
            .filter_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if game.objects.get(receipt.spell).card_def == card(name) =>
                {
                    Some((at, *receipt))
                }
                _ => None,
            })
            .collect()
    };
    let reanimates = casts_of("Reanimate");
    let &[(cast_at, cast)] = reanimates.as_slice() else {
        return Err(format!("the published casts of Reanimate {reanimates:?}"));
    };
    let marks: Vec<usize> = (0..entry)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::Targeted { target, targeting_stack_item, .. })
                    if *target == arbor || *targeting_stack_item == cast.stack_item_id
            )
        })
        .collect();
    let before = r9e_moves_v1(game, cast.spell, cast_at..entry);
    let after = r9e_moves_v1(game, cast.spell, entry + 1..history.len());
    let Some(&resolved) = after.first() else {
        return Err("Reanimate never left the stack".into());
    };
    let others: Vec<usize> = (cast_at + 1..resolved)
        .filter(|&at| {
            at != entry
                && r9e_interferes_v1(history.get(at))
                && !matches!(history.get(at), Some(CommittedEvent::SpellCast { spell, .. })
                    if *spell == cast.spell)
        })
        .collect();
    let losses: Vec<usize> = (cast_at + 1..resolved)
        .filter(|&at| matches!(history.get(at), Some(CommittedEvent::LifeLoss { .. })))
        .collect();
    if cast.controller != actor
        || cast_at >= entry
        || !marks.is_empty()
        || !before.is_empty()
        || !matches!(
            history.get(resolved),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Stack,
                to: Zone::Graveyard,
                ..
            })
        )
        || !others.is_empty()
        || !losses.is_empty()
    {
        return Err(format!(
            "Reanimate cast at {cast_at} by {:?}, Targeted rows {marks:?}, its moves {before:?} \
             before the Arbor's entry at {entry} and {after:?} after it; other rows {others:?} \
             and life losses {losses:?} before it left the stack",
            cast.controller
        ));
    }
    let receipts = token_receipts_v1(game);
    let &[(receipt_at, paid, created)] = receipts.as_slice() else {
        return Err(format!("the paid copies {receipts:?}"));
    };
    let producer = &token_receipt_json_v1(game, paid)["producer"];
    let bolts = casts_of("Lightning Bolt");
    let &[(bolt_at, bolt)] = bolts.as_slice() else {
        return Err(format!("the published casts of Lightning Bolt {bolts:?}"));
    };
    let arbor_after = r9e_moves_v1(game, arbor, entry + 1..history.len());
    let &[left] = arbor_after.as_slice() else {
        return Err(format!("the Arbor's moves after its entry {arbor_after:?}"));
    };
    if created <= resolved
        || game.objects.get(paid).card_def != card("Llanowar Elves")
        || game.objects.get(paid).owner != actor
        || producer["controller"] != serde_json::to_value(actor).unwrap()
        || producer["card_def"].as_u64() != Some(u64::from(card("Springheart Nantuko")))
        || bolt.controller != actor
        || bolt_at <= created
        || left <= bolt_at
        || !matches!(
            history.get(left),
            Some(CommittedEvent::ZoneChange {
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                controller_before,
                ..
            }) if *controller_before == actor
        )
        || live.zone != Zone::Graveyard
        || live.controller != opponent
    {
        return Err(format!(
            "the paid copy {paid:?} created at {created}, its receipt at {receipt_at} with the \
             producer {producer}; Lightning Bolt cast at {bolt_at} by {:?}; the Arbor's \
             departure at {left}: {:?}; today {:?} under {:?}",
            bolt.controller,
            history.get(left),
            live.zone,
            live.controller
        ));
    }
    let names: Vec<String> = (cast_at + 1..resolved)
        .map(|at| r9e_row_name_v1(game, at))
        .collect();
    Ok((
        cast_at,
        resolved,
        format!(
            "Dryad Arbor of mana value 0, a creature card; Reanimate cast at {cast_at} by \
             {actor:?}, the Arbor from the graveyard of {opponent:?} at {entry}, Reanimate from \
             the stack to the graveyard at {resolved}, rows between {names:?}, no life loss; the \
             paid Elves copy {paid:?} created at {created}, receipt at {receipt_at}; Lightning \
             Bolt cast at {bolt_at}, the Arbor to the graveyard at {left} under {actor:?}; today \
             under {:?}, owner {:?}",
            live.controller, live.owner
        ),
    ))
}

/// Put Guide in with Flash and sacrifice it. Stop with the targeted
/// trigger on top of the waiting spell or Aura trigger.
fn r10_flash_guide_v1(
    game: &mut GameState,
    owner: PlayerId,
    waiting: ObjectId,
    flash: ObjectId,
    guide: ObjectId,
    target: ObjectId,
) {
    cast_v1(game, flash, &[]);
    run_until_v1(
        game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.iter().any(|item| item.source == waiting)
                && state.stack.last().is_some_and(|item| {
                    item.source == guide
                        && item.controller == owner
                        && item.kind == crate::state::StackItemKind::TriggeredAbility
                        && item.targets == [Target::Object(target)]
                })
        },
        |_, decision| match decision {
            Decision::ChooseEffectTargets {
                source,
                legal_targets,
                ..
            } if *source == flash && legal_targets.contains(&Target::Object(guide)) => {
                Some(Action::ChooseEffectTarget(Target::Object(guide)))
            }
            Decision::ChooseEffectOption { source, .. } if *source == flash => {
                Some(Action::ChooseEffectOption(1))
            }
            Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } if *spell == guide && legal_targets.contains(&Target::Object(target)) => {
                Some(Action::ChooseTarget(Target::Object(target)))
            }
            _ => None,
        },
    );
    assert_eq!(game.objects.get(guide).zone, Zone::Graveyard);
    assert_eq!(game.objects.get(flash).zone, Zone::Graveyard);
}

/// Flash puts Karmic Guide above a zero-value Reanimate and sacrifices
/// it. The Guide can still return the Arbor itself, in which case the
/// paid copy is already made when Reanimate leaves the stack. If the
/// Guide returns another card, Reanimate supplies the landfall instead.
#[test]
fn flat_v9_round10_eternal_guide_above_zero_value_return() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    for intercept in [true, false] {
        let mut game = ready_v1(actor);
        let owner = if intercept { actor } else { actor.opponent() };
        let caster = owner.opponent();
        let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
        let nantuko = put(&mut game, actor, "Springheart Nantuko", Zone::Hand);
        add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        act_v1(&mut game, Action::CastSpell(nantuko));
        act_v1(&mut game, Action::ChooseSpellMode(1));
        settle_choosing_v1(&mut game, Some(elves));
        let main = |game: &GameState, decision: &Decision, player: PlayerId| {
            game.active_player == player
                && game.step == Step::Main1
                && idle_v1(game, decision)
                && matches!(decision, Decision::CastSpellOrPass { player: priority, .. } if *priority == player)
        };
        if intercept {
            run_until_v1(&mut game, |g, d| main(g, d, caster), |_, _| None);
        }
        let arbor = put(&mut game, owner, "Dryad Arbor", Zone::Graveyard);
        let target = if intercept {
            arbor
        } else {
            put(&mut game, owner, "Gurmag Angler", Zone::Graveyard)
        };
        let guide = put(&mut game, owner, "Karmic Guide", Zone::Hand);
        let flash = put(&mut game, owner, "Flash", Zone::Hand);
        let reanimate = put(&mut game, caster, "Reanimate", Zone::Hand);
        add_mana_v1(&mut game, caster, &[(ManaColor::B, 1)]);
        cast_v1(&mut game, reanimate, &[Target::Object(arbor)]);
        add_mana_v1(&mut game, owner, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        run_until_v1(
            &mut game,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == owner)
                    && state
                        .stack
                        .last()
                        .is_some_and(|item| item.source == reanimate)
            },
            |_, _| None,
        );
        r10_flash_guide_v1(&mut game, owner, reanimate, flash, guide, target);
        assert_eq!(game.objects.get(arbor).zone, Zone::Graveyard);
        add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        settle_choosing_v1(&mut game, None);
        assert_eq!(game.objects.get(arbor).zone, Zone::Battlefield);
        assert_eq!(game.objects.get(arbor).controller, actor);
        assert_eq!(game.objects.get(target).controller, owner);
        assert_eq!(game.objects.get(target).zone, Zone::Battlefield);
        assert_eq!(game.objects.get(reanimate).zone, Zone::Graveyard);
        let moves = |card| r9e_moves_v1(&game, card, 0..game.engine.event_history.len());
        let [entered, left] = moves(guide)[..] else {
            panic!("expected the Guide's entry and sacrifice");
        };
        let entry = moves(arbor)[0];
        let end = moves(reanimate)[0];
        assert!(entered < left && left < moves(flash)[0] && moves(flash)[0] < moves(target)[0]);
        assert_eq!(moves(target)[0] == entry, intercept);
        assert!(moves(target)[0] <= entry && entry < end);
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, created)] = receipts.as_slice() else {
            panic!("one paid Elves copy: {receipts:?}");
        };
        assert!(entry < created);
        assert_eq!(created < end, intercept);
        if intercept {
            run_until_v1(&mut game, |g, d| main(g, d, actor), |_, _| None);
        }
        let bolt = put(&mut game, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(&mut game, actor, &[(ManaColor::R, 1)]);
        cast_v1(&mut game, bolt, &[Target::Object(arbor)]);
        settle_choosing_v1(&mut game, None);
        assert_eq!(game.objects.get(arbor).zone, Zone::Graveyard);
        let label = if intercept {
            "Guide returned Arbor"
        } else {
            "Guide returned Angler"
        };
        finished_verdicts_v1(
            &mut wrong,
            label,
            &reanimated_v1(&game, actor, paid),
            &[("unexplained Insect", &|state: &GameState| {
                let mut altered = state.clone();
                let insect = crate::card_def::card_id_by_name(
                    crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN,
                )
                .unwrap();
                crate::event::propose_and_commit(
                    &mut altered,
                    crate::event::ProposedEvent::create_token(insect, actor),
                );
                altered
            })],
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The Guide's target cannot explain an extra landfall when Stifle
/// counters its trigger. Check both a spell that resolves after Stifle
/// and a surviving Aura bound to the Arbor. Without Stifle, Guide can
/// really return its controller's Arbor before the Aura's trigger.
#[test]
fn flat_v9_round10_eternal_stifled_guide_before_arbor() {
    r10_stifled_before_arbor_v1(
        "Flash",
        &[
            ("Guide stifled before Reanimate", false, true),
            ("Guide stifled before Animate Dead", true, true),
            ("Guide returned Arbor before Animate Dead", true, false),
        ],
    );
}

/// The same stifled response via a Necromancy whose cleanup has removed
/// the last live evidence of its target.
#[test]
fn flat_v9_round10_eternal_stifled_necromancy_before_arbor() {
    r10_stifled_before_arbor_v1(
        "Necromancy",
        &[
            ("Necromancy stifled before Reanimate", false, true),
            ("Necromancy stifled before Animate Dead", true, true),
        ],
    );
}

fn r10_stifled_before_arbor_v1(response: &str, cases: &[(&str, bool, bool)]) {
    competing_arbor_return_v1(response, cases, false);
}

/// Animate Dead's evidence must still distinguish a genuine Guide
/// interception from a countered trigger once the Arbor leaves.
#[test]
fn flat_v9_round11_eternal_departed_animated_arbor() {
    competing_arbor_return_v1(
        "Flash",
        &[
            ("Guide stifled before departed Arbor", true, true),
            ("Guide returned departed Arbor", true, false),
        ],
        true,
    );
    competing_arbor_return_v1(
        "Necromancy",
        &[("Necromancy stifled before departed Arbor", true, true)],
        true,
    );
}

#[test]
fn flat_v9_round12_eternal_countered_landfall_after_guide_return() {
    competing_arbor_return_with_counter_v1(
        "Flash",
        &[("Guide returned Arbor, landfall countered", true, false)],
        true,
        true,
    );
}

fn competing_arbor_return_v1(response: &str, cases: &[(&str, bool, bool)], bolt: bool) {
    competing_arbor_return_with_counter_v1(response, cases, bolt, false);
}

fn competing_arbor_return_with_counter_v1(
    response: &str,
    cases: &[(&str, bool, bool)],
    bolt: bool,
    counter_landfall: bool,
) {
    let actor = PlayerId::P0;
    let caster = actor.opponent();
    let main = |game: &GameState, decision: &Decision, player: PlayerId| {
        game.active_player == player
            && game.step == Step::Main1
            && idle_v1(game, decision)
            && matches!(decision, Decision::CastSpellOrPass { player: priority, .. } if *priority == player)
    };
    let mut wrong = Vec::new();
    for &(name, aura, stifled) in cases {
        let mut game = ready_v1(actor);
        let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
        let nantuko = put(&mut game, actor, "Springheart Nantuko", Zone::Hand);
        add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        act_v1(&mut game, Action::CastSpell(nantuko));
        act_v1(&mut game, Action::ChooseSpellMode(1));
        settle_choosing_v1(&mut game, Some(elves));
        if stifled || counter_landfall {
            springheart_landfall_v1(&mut game, actor, false);
        }
        run_until_v1(&mut game, |g, d| main(g, d, caster), |_, _| None);
        let arbor = put(&mut game, actor, "Dryad Arbor", Zone::Graveyard);
        let target = if stifled {
            put(&mut game, actor, "Gurmag Angler", Zone::Graveyard)
        } else {
            arbor
        };
        let answer = put(&mut game, actor, response, Zone::Hand);
        let guide =
            (response == "Flash").then(|| put(&mut game, actor, "Karmic Guide", Zone::Hand));
        let spell = if aura { "Animate Dead" } else { "Reanimate" };
        let waiting = put(&mut game, caster, spell, Zone::Hand);
        add_mana_v1(&mut game, caster, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        cast_v1(&mut game, waiting, &[Target::Object(arbor)]);
        if guide.is_some() {
            add_mana_v1(&mut game, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        } else {
            add_mana_v1(&mut game, actor, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        }
        run_until_v1(
            &mut game,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && state.stack.last().is_some_and(|item| {
                        item.source == waiting
                            && (!aura || item.kind == crate::state::StackItemKind::TriggeredAbility)
                    })
            },
            |_, _| None,
        );
        if let Some(guide) = guide {
            r10_flash_guide_v1(&mut game, actor, waiting, answer, guide, target);
        } else {
            cast_v1(&mut game, answer, &[]);
            let target = Target::Object(target);
            run_until_v1(
                &mut game,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state.stack.iter().any(|item| item.source == waiting)
                        && state.stack.last().is_some_and(|item| {
                            item.source == answer
                                && item.kind == crate::state::StackItemKind::TriggeredAbility
                                && item.targets == [target]
                        })
                },
                |_, decision| match decision {
                    Decision::ChooseTargets {
                        spell,
                        legal_targets,
                        ..
                    } if *spell == answer && legal_targets.contains(&target) => {
                        Some(Action::ChooseTarget(target))
                    }
                    _ => None,
                },
            );
        }
        assert_eq!(game.objects.get(arbor).zone, Zone::Graveyard);
        if counter_landfall {
            assert!(aura && !stifled && guide.is_some());
            run_until_v1(
                &mut game,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state.objects.get(arbor).zone == Zone::Battlefield
                        && state.stack.last().is_some_and(|item| {
                            item.source == nantuko
                                && item.controller == actor
                                && item.kind == crate::state::StackItemKind::TriggeredAbility
                        })
                },
                |_, _| None,
            );
        }
        let trigger = game.stack.last().unwrap().v4.stack_item_id;
        let counter = if stifled || counter_landfall {
            let stifle = put(&mut game, caster, "Stifle", Zone::Hand);
            add_mana_v1(&mut game, caster, &[(ManaColor::U, 1)]);
            run_until_v1(
                &mut game,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state
                            .stack
                            .last()
                            .is_some_and(|item| item.v4.stack_item_id == trigger)
                },
                |_, _| None,
            );
            cast_stifle_v1(&mut game, stifle, trigger);
            assert!(game.stack.iter().any(|item| {
                item.source == stifle && item.targets == [Target::StackItem(trigger)]
            }));
            Some(stifle)
        } else {
            add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
            None
        };
        settle_choosing_v1(&mut game, None);
        assert_eq!(game.objects.get(arbor).zone, Zone::Battlefield);
        assert_eq!(
            game.objects.get(arbor).controller,
            if stifled { caster } else { actor }
        );
        let moves = |id| r9e_moves_v1(&game, id, 0..game.engine.event_history.len());
        let entry = moves(arbor)[0];
        if let Some(stifle) = counter {
            if counter_landfall {
                use crate::copy_entry_v1::{CounteredAbilityKindV1, ProvenanceV1};
                assert!(entry < moves(stifle)[0]);
                assert!(
                    game.engine.event_history[entry + 1..game.engine.event_history.len()]
                        .iter()
                        .any(|row| match row {
                            CommittedEvent::CopyEntryProvenanceV1 { journal } => matches!(
                                journal.as_ref(),
                                ProvenanceV1::AbilityCountered {
                                    stack_item,
                                    kind: CounteredAbilityKindV1::SpringheartLandfall { producer },
                                } if *stack_item == trigger
                                    && producer.source == nantuko
                                    && producer.controller == actor
                            ),
                            _ => false,
                        })
                );
            } else {
                assert_eq!(game.objects.get(target).zone, Zone::Graveyard);
                assert!(moves(answer)[0] < moves(stifle)[0] && moves(stifle)[0] < entry);
            }
        }
        if aura {
            let link = |object| crate::state::ObjectLinkV4 {
                object,
                zone_change_count: game.objects.get(object).zone_change_count,
            };
            let pair = (link(waiting), link(arbor));
            assert_eq!(
                game.eternal_v1
                    .as_ref()
                    .unwrap()
                    .e7a
                    .animated
                    .contains(&pair),
                stifled
            );
            assert_eq!(
                game.objects.get(waiting).v4.attached_to,
                stifled.then_some(link(arbor))
            );
            assert_eq!(
                game.objects.get(waiting).zone,
                if stifled {
                    Zone::Battlefield
                } else {
                    Zone::Graveyard
                }
            );
        } else {
            let end = moves(waiting)[0];
            assert!(entry < end);
            assert!(!game.engine.event_history[entry + 1..end]
                .iter()
                .any(|event| matches!(event, CommittedEvent::CreateToken { .. })));
        }
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, created)] = receipts.as_slice() else {
            panic!("one paid copy: {receipts:?}");
        };
        assert_eq!(created < entry, stifled || counter_landfall);
        run_until_v1(&mut game, |g, d| main(g, d, actor), |_, _| None);
        if guide.is_none() {
            assert_eq!(game.objects.get(answer).zone, Zone::Graveyard);
            assert!(entry < r9e_moves_v1(&game, answer, 0..game.engine.event_history.len())[1]);
        }
        let extra = |state: &GameState| {
            let mut altered = state.clone();
            let insect =
                crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN)
                    .unwrap();
            crate::event::propose_and_commit(
                &mut altered,
                crate::event::ProposedEvent::create_token(insect, actor),
            );
            altered
        };
        if bolt {
            assert!(aura);
            if stifled {
                let finished = reanimated_v1(&game, actor, paid);
                finished_verdicts_v1(
                    &mut wrong,
                    &format!("{name}, still attached"),
                    &finished,
                    &[("pair deleted and extra Insect", &|state| {
                        let mut altered = extra(state);
                        let pairs = &mut altered.eternal_v1.as_mut().unwrap().e7a.animated;
                        assert_eq!(pairs.len(), 1);
                        pairs.clear();
                        altered
                    })],
                );
            }
            let spell = put(&mut game, actor, "Lightning Bolt", Zone::Hand);
            add_mana_v1(&mut game, actor, &[(ManaColor::R, 1)]);
            cast_v1(&mut game, spell, &[Target::Object(arbor)]);
            settle_choosing_v1(&mut game, None);
            assert_eq!(game.objects.get(arbor).zone, Zone::Graveyard);
            assert_eq!(game.objects.get(waiting).zone, Zone::Graveyard);
            assert!(game.eternal_v1.as_ref().unwrap().e7a.animated.is_empty());
            let history = &game.engine.event_history;
            let left = |id| r9e_moves_v1(&game, id, entry + 1..history.len())[0];
            assert_eq!(left(arbor) < left(waiting), stifled);
            let step_tokens = history[entry + 1..left(arbor)]
                .iter()
                .take_while(|row| !crate::copy_entry_v1::is_step_boundary(row))
                .filter(|row| {
                    matches!(row, CommittedEvent::CreateToken { controller, .. } if *controller == actor)
                })
                .count();
            assert_eq!(step_tokens, usize::from(!stifled && !counter_landfall));
        }
        finished_verdicts_v1(
            &mut wrong,
            name,
            &reanimated_v1(&game, actor, paid),
            &[("unexplained Insect", &extra)],
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Animate Dead spent its only return on the Angler. The opponent
/// returned their own Arbor above it. Neither supplied our second landfall.
#[test]
fn flat_v9_round12_eternal_animate_dead_bound_elsewhere() {
    let actor = PlayerId::P0;
    let other = actor.opponent();
    let mut game = ready_v1(actor);
    let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut game, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    act_v1(&mut game, Action::CastSpell(nantuko));
    act_v1(&mut game, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut game, Some(elves));
    springheart_landfall_v1(&mut game, actor, false);

    let angler = put(&mut game, actor, "Gurmag Angler", Zone::Graveyard);
    let arbor = put(&mut game, other, "Dryad Arbor", Zone::Graveyard);
    let aura = put(&mut game, actor, "Animate Dead", Zone::Hand);
    let flash = put(&mut game, other, "Flash", Zone::Hand);
    let guide = put(&mut game, other, "Karmic Guide", Zone::Hand);
    add_mana_v1(&mut game, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    cast_v1(&mut game, aura, &[Target::Object(angler)]);
    run_until_v1(
        &mut game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == other)
                && state.stack.last().is_some_and(|item| {
                    item.source == aura
                        && item.kind == crate::state::StackItemKind::TriggeredAbility
                })
        },
        |_, _| None,
    );
    add_mana_v1(&mut game, other, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    r10_flash_guide_v1(&mut game, other, aura, flash, guide, arbor);
    settle_choosing_v1(&mut game, None);

    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let moved = |id| r9e_moves_v1(&game, id, 0..game.engine.event_history.len())[0];
    assert!(created < moved(aura) && moved(aura) < moved(arbor) && moved(arbor) < moved(angler));
    assert_eq!(game.objects.get(arbor).controller, other);
    assert_eq!(game.objects.get(angler).controller, actor);
    let link = |object| crate::state::ObjectLinkV4 {
        object,
        zone_change_count: game.objects.get(object).zone_change_count,
    };
    assert_eq!(game.objects.get(aura).v4.attached_to, Some(link(angler)));
    assert_eq!(
        game.eternal_v1.as_ref().unwrap().e7a.animated,
        vec![(link(aura), link(angler))]
    );

    let mut wrong = Vec::new();
    let finished = reanimated_v1(&game, actor, paid);
    finished_verdicts_v1(
        &mut wrong,
        "opposing Guide above Animate Dead bound elsewhere",
        &finished,
        &[("unexplained Insect", &|state| {
            let mut altered = state.clone();
            let insect =
                crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN)
                    .unwrap();
            crate::event::propose_and_commit(
                &mut altered,
                crate::event::ProposedEvent::create_token(insect, actor),
            );
            altered
        })],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 13a of PR #1173 (rulings 1529-1538): that game, with the Angler
/// destroyed in the actor's next turn, so the Aura falls and its pair is
/// pruned before the restore. The Angler's return from the actor's
/// graveyard came right after the opponent's Arbor, before anything else
/// was cast, published, entered or left the stack. The opponent's Guide
/// returns only from its controller's graveyard, so that return was Animate
/// Dead's single one, and the Aura followed the Angler off the battlefield
/// while the Arbor stayed. The actor never controlled the Arbor's return.
#[test]
fn flat_v9_round13_eternal_animate_dead_bound_elsewhere_pruned() {
    let actor = PlayerId::P0;
    let other = actor.opponent();
    let main = |state: &GameState, decision: &Decision, player: PlayerId| {
        state.active_player == player
            && state.step == Step::Main1
            && idle_v1(state, decision)
            && matches!(decision, Decision::CastSpellOrPass { player: priority, .. } if *priority == player)
    };
    let mut game = ready_v1(actor);
    let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut game, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    act_v1(&mut game, Action::CastSpell(nantuko));
    act_v1(&mut game, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut game, Some(elves));
    springheart_landfall_v1(&mut game, actor, false);

    let angler = put(&mut game, actor, "Gurmag Angler", Zone::Graveyard);
    let arbor = put(&mut game, other, "Dryad Arbor", Zone::Graveyard);
    let aura = put(&mut game, actor, "Animate Dead", Zone::Hand);
    let flash = put(&mut game, other, "Flash", Zone::Hand);
    let guide = put(&mut game, other, "Karmic Guide", Zone::Hand);
    add_mana_v1(&mut game, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    cast_v1(&mut game, aura, &[Target::Object(angler)]);
    run_until_v1(
        &mut game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == other)
                && state.stack.last().is_some_and(|item| {
                    item.source == aura
                        && item.kind == crate::state::StackItemKind::TriggeredAbility
                })
        },
        |_, _| None,
    );
    add_mana_v1(&mut game, other, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    r10_flash_guide_v1(&mut game, other, aura, flash, guide, arbor);
    settle_choosing_v1(&mut game, None);
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid copy: {receipts:?}");
    };
    let entry = r9e_moves_v1(&game, arbor, 0..game.engine.event_history.len())[0];
    let returned = r9e_moves_v1(&game, angler, 0..game.engine.event_history.len());
    assert_eq!(returned.len(), 1);
    assert!(created < entry && entry < returned[0]);
    assert!(!game
        .engine
        .event_history
        .iter()
        .enumerate()
        .any(|(at, row)| {
            entry < at
                && at < returned[0]
                && matches!(
                    row,
                    CommittedEvent::ZoneChange {
                        to: Zone::Battlefield,
                        ..
                    } | CommittedEvent::ZoneChange {
                        from: Zone::Stack,
                        ..
                    } | CommittedEvent::PublishedCastIdentityV1 { .. }
                        | CommittedEvent::SpellCast { .. }
                        | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
                )
        }));
    assert_eq!(game.eternal_v1.as_ref().unwrap().e7a.animated.len(), 1);

    // The actor's next turn: Cast Down on the Angler.
    run_until_v1(&mut game, |g, d| main(g, d, other), |_, _| None);
    run_until_v1(&mut game, |g, d| main(g, d, actor), |_, _| None);
    let removal = put(&mut game, actor, "Cast Down", Zone::Hand);
    add_mana_v1(&mut game, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    cast_v1(&mut game, removal, &[Target::Object(angler)]);
    settle_choosing_v1(&mut game, None);
    let history = &game.engine.event_history;
    let boundary = (entry + 1..history.len())
        .find(|&at| {
            history
                .get(at)
                .is_some_and(crate::copy_entry_v1::is_step_boundary)
        })
        .unwrap();
    assert!(returned[0] < boundary);
    let died = r9e_moves_v1(&game, angler, boundary..history.len());
    let fell = r9e_moves_v1(&game, aura, entry + 1..history.len());
    assert_eq!((died.len(), fell.len()), (1, 1));
    assert!(died[0] < fell[0]);
    assert_eq!(game.objects.get(angler).zone, Zone::Graveyard);
    assert_eq!(game.objects.get(aura).zone, Zone::Graveyard);
    assert!(game.eternal_v1.as_ref().unwrap().e7a.animated.is_empty());
    assert_eq!(game.objects.get(arbor).zone, Zone::Battlefield);
    assert_eq!(game.objects.get(arbor).controller, other);

    let mut wrong = Vec::new();
    let finished = reanimated_v1(&game, actor, paid);
    finished_verdicts_v1(
        &mut wrong,
        "opposing Guide above Animate Dead bound elsewhere, Angler gone after the step",
        &finished,
        &[("unexplained Insect", &|state| {
            let mut altered = state.clone();
            let insect =
                crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN)
                    .unwrap();
            crate::event::propose_and_commit(
                &mut altered,
                crate::event::ProposedEvent::create_token(insect, actor),
            );
            altered
        })],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Both spells can return the Arbor. The Crypt takes the Angler from
/// the other graveyard while Necromancy's trigger is above Reanimate.
/// Either the trigger loses its target and Reanimate succeeds, or the
/// opponent returns the Arbor and Reanimate has no target left.
#[test]
fn flat_v9_round10_eternal_necromancy_above_zero_value_return() {
    r10_opposing_necromancy_v1(&[(false, false), (true, false)]);
}

/// The surviving Necromancy pair also decides against an earlier
/// Animate Dead trigger whose Aura fell off after the return.
#[test]
fn flat_v9_round10_eternal_necromancy_above_animate_dead() {
    r10_opposing_necromancy_v1(&[(true, true)]);
}

fn r10_opposing_necromancy_v1(cases: &[(bool, bool)]) {
    opposing_necromancy_response_v1(cases, false);
}

fn opposing_necromancy_response_v1(cases: &[(bool, bool)], guided: bool) {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    for &(intercept, aura) in cases {
        let mut game = ready_v1(actor);
        let owner = if intercept { actor } else { opponent };
        let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
        let nantuko = put(&mut game, actor, "Springheart Nantuko", Zone::Hand);
        let arbor = put(&mut game, owner, "Dryad Arbor", Zone::Graveyard);
        let angler = put(
            &mut game,
            if guided { actor } else { owner.opponent() },
            "Gurmag Angler",
            Zone::Graveyard,
        );
        let crypt = (!guided).then(|| put(&mut game, actor, "Tormod's Crypt", Zone::Battlefield));
        let necro = put(&mut game, opponent, "Necromancy", Zone::Hand);
        add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        act_v1(&mut game, Action::CastSpell(nantuko));
        act_v1(&mut game, Action::ChooseSpellMode(1));
        settle_choosing_v1(&mut game, Some(elves));
        if intercept {
            // The actor's only landfall will be this Forest.
            springheart_landfall_v1(&mut game, actor, false);
        }
        let spell = if aura { "Animate Dead" } else { "Reanimate" };
        let waiting = put(&mut game, actor, spell, Zone::Hand);
        add_mana_v1(&mut game, actor, &[(ManaColor::B, 1)]);
        if aura {
            add_mana_v1(&mut game, actor, &[(ManaColor::C, 1)]);
        }
        cast_v1(&mut game, waiting, &[Target::Object(arbor)]);
        add_mana_v1(&mut game, opponent, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        run_until_v1(
            &mut game,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == opponent)
                    && state.stack.last().is_some_and(|item| {
                        item.source == waiting
                            && (!aura || item.kind == crate::state::StackItemKind::TriggeredAbility)
                    })
            },
            |_, _| None,
        );
        cast_v1(&mut game, necro, &[]);
        let target = Target::Object(if intercept { arbor } else { angler });
        run_until_v1(
            &mut game,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && state.stack.iter().any(|item| item.source == waiting)
                    && state.stack.last().is_some_and(|item| {
                        item.source == necro
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                            && item.targets == [target]
                    })
            },
            |_, decision| match decision {
                Decision::ChooseTargets {
                    spell,
                    legal_targets,
                    ..
                } if *spell == necro && legal_targets.contains(&target) => {
                    Some(Action::ChooseTarget(target))
                }
                _ => None,
            },
        );
        if let Some(crypt) = crypt {
            activate_v1(&mut game, crypt, 0, &[Target::Player(owner.opponent())]);
        } else {
            assert!(intercept);
            r11_flash_above_necromancy_v1(&mut game, actor, necro, angler);
        }
        if !intercept {
            add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        }
        settle_choosing_v1(&mut game, None);
        let live = game.objects.get(arbor);
        assert_eq!(live.zone, Zone::Battlefield);
        assert_eq!(live.controller, owner.opponent());
        assert_eq!(game.objects.get(necro).zone, Zone::Battlefield);
        assert_eq!(game.objects.get(waiting).zone, Zone::Graveyard);
        assert_eq!(
            game.objects.get(angler).zone,
            if guided {
                Zone::Battlefield
            } else {
                Zone::Exile
            }
        );
        let link = |object| crate::state::ObjectLinkV4 {
            object,
            zone_change_count: game.objects.get(object).zone_change_count,
        };
        let paired = game.eternal_v1.as_ref().is_some_and(|eternal| {
            eternal
                .c5c
                .necromancies
                .contains(&(link(necro), Some(link(arbor))))
        });
        assert_eq!(paired, intercept);
        assert_eq!(
            game.objects.get(necro).v4.attached_to,
            intercept.then(|| link(arbor))
        );
        let first_move =
            |object| r9e_moves_v1(&game, object, 0..game.engine.event_history.len())[0];
        let entry = first_move(arbor);
        assert!(first_move(necro) < first_move(angler));
        if aura {
            let moves = r9e_moves_v1(&game, waiting, 0..game.engine.event_history.len());
            let [entered, left] = moves[..] else {
                panic!("the Aura entered and left");
            };
            assert!(entered < first_move(necro) && first_move(angler) < entry && entry < left);
        } else {
            assert!(first_move(angler) < entry && entry < first_move(waiting));
        }
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, created)] = receipts.as_slice() else {
            panic!("one paid copy: {receipts:?}");
        };
        assert_eq!(created < entry, intercept);
        if !intercept {
            // Remove the live-controller fallback.
            let bolt = put(&mut game, actor, "Lightning Bolt", Zone::Hand);
            add_mana_v1(&mut game, actor, &[(ManaColor::R, 1)]);
            cast_v1(&mut game, bolt, &[Target::Object(arbor)]);
            settle_choosing_v1(&mut game, None);
            assert_eq!(game.objects.get(arbor).zone, Zone::Graveyard);
        }
        let label = if guided && aura {
            "Guide returned Angler above Necromancy and Animate Dead"
        } else if guided {
            "Guide returned Angler above Necromancy and Reanimate"
        } else if aura {
            "Necromancy returned the Arbor above Animate Dead"
        } else if intercept {
            "Necromancy returned the Arbor"
        } else {
            "Necromancy lost the Angler"
        };
        finished_verdicts_v1(
            &mut wrong,
            label,
            &reanimated_v1(&game, actor, paid),
            &[("extra Insect", &|state: &GameState| {
                let mut altered = state.clone();
                let insect = crate::card_def::card_id_by_name(
                    crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN,
                )
                .unwrap();
                crate::event::propose_and_commit(
                    &mut altered,
                    crate::event::ProposedEvent::create_token(insect, actor),
                );
                altered
            })],
        );
        if !intercept {
            let turn = game.turn;
            run_until_v1(
                &mut game,
                |state, decision| {
                    state.active_player == actor
                        && state.turn > turn
                        && state.step == Step::Main1
                        && idle_v1(state, decision)
                },
                |_, _| None,
            );
            assert_eq!(game.objects.get(necro).zone, Zone::Graveyard);
            finished_verdicts_v1(
                &mut wrong,
                "lost target after cleanup",
                &reanimated_v1(&game, actor, paid),
                &[],
            );
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// The Guide and the creature it returns both belong to the active player.
/// The Angler was already in that graveyard when Necromancy entered.
fn r11_flash_above_necromancy_v1(
    game: &mut GameState,
    actor: PlayerId,
    necro: ObjectId,
    angler: ObjectId,
) {
    let priority = |state: &GameState, decision: &Decision| {
        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
            && state.stack.last().is_some_and(|item| {
                item.source == necro && item.kind == crate::state::StackItemKind::TriggeredAbility
            })
    };
    run_until_v1(game, priority, |_, _| None);
    assert_eq!(game.objects.get(angler).zone, Zone::Graveyard);
    let guide = put(game, actor, "Karmic Guide", Zone::Hand);
    let flash = put(game, actor, "Flash", Zone::Hand);
    add_mana_v1(game, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    r10_flash_guide_v1(game, actor, necro, flash, guide, angler);
    run_until_v1(game, priority, |_, _| None);
    assert_eq!(game.objects.get(angler).zone, Zone::Battlefield);
    assert_eq!(game.objects.get(angler).controller, actor);
    let moves = |id| r9e_moves_v1(game, id, 0..game.engine.event_history.len());
    let [entered, left] = moves(guide)[..] else {
        panic!("the Guide entered and left")
    };
    assert!(moves(necro)[0] < entered && entered < left && left < moves(flash)[0]);
    assert!(moves(flash)[0] < moves(angler)[0]);
}

fn return_angler_above_necromancy_v1(
    game: &mut GameState,
    actor: PlayerId,
    necro: ObjectId,
    angler: ObjectId,
    name: &str,
    origin: Zone,
) {
    let priority = |state: &GameState, decision: &Decision| {
        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
            && state.stack.last().is_some_and(|item| {
                item.source == necro && item.kind == crate::state::StackItemKind::TriggeredAbility
            })
    };
    run_until_v1(game, priority, |_, _| None);
    assert_eq!(game.objects.get(angler).zone, Zone::Graveyard);
    let spell = put(game, actor, name, origin);
    let destination = if origin == Zone::Graveyard {
        let mage = put(game, actor, "Snapcaster Mage", Zone::Hand);
        add_mana_v1(game, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        cast_v1(game, mage, &[]);
        run_until_v1(game, priority, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(spell)) =>
            {
                Some(Action::ChooseTarget(Target::Object(spell)))
            }
            _ => None,
        });
        assert!(crate::eternal_lurrus_v1::flashback_granted(
            game,
            spell,
            game.objects.get(spell).zone_change_count
        ));
        Zone::Exile
    } else {
        assert_eq!(origin, Zone::Hand);
        Zone::Graveyard
    };
    let generic = if name == "Shallow Grave" { 1 } else { 2 };
    add_mana_v1(game, actor, &[(ManaColor::B, 1), (ManaColor::C, generic)]);
    cast_v1(game, spell, &[]);
    run_until_v1(game, priority, |_, _| None);
    assert_eq!(game.objects.get(spell).zone, destination);
    assert_eq!(game.objects.get(angler).zone, Zone::Battlefield);
    assert_eq!(game.objects.get(angler).controller, actor);
    let history = &game.engine.event_history;
    let moves = |id| r9e_moves_v1(game, id, 0..history.len());
    let cast = (0..history.len())
        .find(|&i| {
            matches!(history.get(i), Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if receipt.spell == spell && receipt.controller == actor && receipt.origin_zone == origin)
        })
        .unwrap();
    assert!(
        moves(necro)[0] < cast && cast < moves(angler)[0] && moves(angler)[0] < moves(spell)[0]
    );
    let departure = history.get(moves(spell)[0]);
    assert!(matches!(
        departure,
        Some(CommittedEvent::ZoneChange { from: Zone::Stack, to, .. }) if *to == destination
    ));
    let creature = crate::state::ObjectLinkV4 {
        object: angler,
        zone_change_count: game.objects.get(angler).zone_change_count,
    };
    let eternal = game.eternal_v1.as_ref().unwrap();
    if name == "Shallow Grave" {
        assert!(eternal.e7a.shallow_graves.iter().any(|record| {
            record.source.source == spell
                && record.controller == actor
                && record.creature == creature
        }));
    } else {
        assert!(eternal.c5c.dance_exiles.contains(&(creature, actor)));
    }
}

#[test]
fn flat_v9_round12_eternal_shallow_grave_before_departed_necromancy() {
    departed_necromancy_after_return_v1(
        R9lRouteV1::SpellReturn("Shallow Grave", Zone::Hand),
        "Shallow Grave",
    );
}

#[test]
fn flat_v9_round12h_eternal_flashback_before_departed_necromancy() {
    departed_necromancy_after_return_v1(
        R9lRouteV1::SpellReturn("Shallow Grave", Zone::Graveyard),
        "Shallow Grave cast with Snapcaster Mage",
    );
}

#[test]
fn flat_v9_round12_eternal_corpse_dance_before_departed_necromancy() {
    departed_necromancy_after_return_v1(
        R9lRouteV1::SpellReturn("Corpse Dance", Zone::Hand),
        "Corpse Dance",
    );
}

/// Once both the Aura and the Image have left, the earlier Guide
/// accounts for the other return, even without a target publication.
#[test]
fn flat_v9_round11_eternal_guide_before_departed_necromancy() {
    departed_necromancy_after_return_v1(
        R9lRouteV1::Guided,
        "independent Guide before the departed pair",
    );
}

fn departed_necromancy_after_return_v1(route: R9lRouteV1, label: &str) {
    let actor = PlayerId::P0;
    let (settled, [image, necro]) = r9l_game_v1(actor, true, route);
    let game = settled.expect("the response returned the Angler and Necromancy returned the Image");
    let history = &game.engine.event_history;
    let moves = |id| r9e_moves_v1(&game, id, 0..history.len());
    let [entry, left] = moves(image)[..] else {
        panic!("the Image entered and left")
    };
    let [entered, departed] = moves(necro)[..] else {
        panic!("Necromancy entered and left")
    };
    assert!(entered < entry && entry < departed && departed < left);
    assert!(game
        .eternal_v1
        .as_ref()
        .unwrap()
        .c5c
        .necromancies
        .is_empty());
    for at in [departed, left] {
        assert!(matches!(history.get(at), Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield, controller_before, ..
        }) if *controller_before == actor));
    }
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid Elves copy: {receipts:?}")
    };
    assert!(entry < created);
    let cast = (0..entered)
        .find(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt }) if receipt.spell == necro
            )
        })
        .unwrap();
    let mut wrong = Vec::new();
    finished_verdicts_v1(
        &mut wrong,
        label,
        &reanimated_v1(&game, actor, paid),
        &[("missing Necromancy cast", &|state| {
            r9_unrelated_row_v1(state, cast)
        })],
    );
    if let R9lRouteV1::SpellReturn(spell, _) = route {
        let response = (entered + 1..entry)
            .find(|&at| {
                matches!(history.get(at), Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if game.objects.get(receipt.spell).name == spell)
            })
            .unwrap();
        let turn = game.turn;
        let mut later = game.clone();
        run_until_v1(
            &mut later,
            |state, decision| {
                state.active_player == actor
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
            },
            |_, _| None,
        );
        let eternal = later.eternal_v1.as_ref().unwrap();
        assert!(eternal.e7a.shallow_graves.is_empty() && eternal.c5c.dance_exiles.is_empty());
        assert!(later
            .exile
            .iter()
            .any(|id| later.objects.get(*id).name == "Gurmag Angler"));
        finished_verdicts_v1(
            &mut wrong,
            &format!("{label} after the delayed exile"),
            &reanimated_v1(&later, actor, paid),
            &[("missing response publication", &|state| {
                r9_unrelated_row_v1(state, response)
            })],
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 13b of PR #1173 (rulings 1539-1546): at `caster`'s priority with
/// Necromancy's trigger waiting on top, `caster` casts the prepared
/// Ancestral Recall `copy` from exile at itself; it resolves first, while
/// the Image still lies in its graveyard.
fn prepared_recall_above_necromancy_v1(
    game: &mut GameState,
    caster: PlayerId,
    necro: ObjectId,
    image: ObjectId,
    copy: ObjectId,
) {
    let priority = |state: &GameState, decision: &Decision| {
        matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
            && state.stack.last().is_some_and(|item| {
                item.source == necro && item.kind == crate::state::StackItemKind::TriggeredAbility
            })
    };
    run_until_v1(game, priority, |_, _| None);
    assert_eq!(game.objects.get(image).zone, Zone::Graveyard);
    add_mana_v1(game, caster, &[(ManaColor::U, 1)]);
    cast_v1(game, copy, &[Target::Player(caster)]);
    run_until_v1(game, priority, |_, _| None);
    assert_eq!(game.objects.get(image).zone, Zone::Graveyard);
    assert!(!game.stack.iter().any(|item| item.source == copy));
}

/// Round 13b of PR #1173 (rulings 1539-1546): the direct returning R9L game
/// with Necromancy's trigger, aimed at the opponent's Image, answered by the
/// actor's prepared Ancestral Recall (Emeritus of Ideation's copy, cast
/// from exile). The copy resolves and leaves the stack by its own cast
/// identity (`PrepareCopyCeasedV1`), with no move of its card. Necromancy
/// then returns the Image as the actor's land, its only landfall, which
/// pays for the copy of the Elves; Necromancy and the Image both depart, so
/// no record binds the return.
///
/// - Facts: the actual order of the casts (Emeritus, Necromancy, the copy),
///   the copy's cessation, the return and both departures under the actor,
///   in one step.
/// - Held: the genuine game, the Metamorph copying the paid copy, live and
///   under B21.
/// - Refused: the copy's cessation replaced by an unrelated row, naming
///   Emeritus of Ideation's cast instead, or recorded only after the
///   Metamorph's copy entry (each leaves the copy waiting above the trigger
///   at the return), and Necromancy's published cast replaced by an
///   unrelated row.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13b_eternal_prepared_recall_before_departed_necromancy() {
    let actor = PlayerId::P0;
    let label = "R13b prepared Recall before the departed pair";
    let (settled, [image, necro]) = r9l_game_v1(actor, true, R9lRouteV1::Prepared);
    let game = settled.expect("the prepared Recall resolved and Necromancy returned the Image");
    let history = &game.engine.event_history;
    let moves = |id| r9e_moves_v1(&game, id, 0..history.len());
    let [entry, left] = moves(image)[..] else {
        panic!("the Image entered and left")
    };
    let [entered, departed] = moves(necro)[..] else {
        panic!("Necromancy entered and left")
    };
    assert!(entered < entry && entry < departed && departed < left);
    assert!(game
        .eternal_v1
        .as_ref()
        .unwrap()
        .c5c
        .necromancies
        .is_empty());
    assert!(matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Graveyard,
            to: Zone::Battlefield,
            controller_before,
            ..
        }) if *controller_before == actor.opponent()
    ));
    for at in [departed, left] {
        assert!(matches!(history.get(at), Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield, controller_before, ..
        }) if *controller_before == actor));
    }
    // The actor's published casts, found by name: the row, the spell and its
    // cast identity.
    let cast = |name: &str| {
        (0..history.len())
            .find_map(|at| match history.get(at) {
                Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                    if receipt.controller == actor
                        && game.objects.get(receipt.spell).name == name =>
                {
                    Some((at, receipt.spell, receipt.stack_item_id))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{name}'s published cast"))
    };
    let (emeritus_cast, emeritus, emeritus_identity) = cast("Emeritus of Ideation");
    let (necro_cast, necro_spell, _) = cast("Necromancy");
    let (copy_cast, copy, copy_identity) = cast("Ancestral Recall");
    assert_eq!(necro_spell, necro);
    assert_eq!(game.objects.get(emeritus).zone, Zone::Battlefield);
    assert!(history
        .iter()
        .any(|row| matches!(row, CommittedEvent::SpellCast { spell, .. } if *spell == copy)));
    // The copy left the stack by its own cast identity, with no move of its
    // card off the stack.
    assert!(!history.iter().any(|row| matches!(
        row,
        CommittedEvent::ZoneChange { object, from: Zone::Stack, .. } if *object == copy
    )));
    let ceased = (0..history.len())
        .find(|&at| {
            matches!(history.get(at),
                Some(CommittedEvent::PrepareCopyCeasedV1 { stack_item_id })
                    if *stack_item_id == copy_identity)
        })
        .expect("the copy ceased by its cast identity");
    assert!(
        emeritus_cast < necro_cast
            && necro_cast < entered
            && entered < copy_cast
            && copy_cast < ceased
            && ceased < entry
    );
    assert!(!history[necro_cast..=left]
        .iter()
        .any(crate::copy_entry_v1::is_step_boundary));
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid Elves copy: {receipts:?}")
    };
    assert!(entry < created);
    let renamed = |state: &GameState| {
        let mut altered = state.clone();
        let rows = &mut altered.engine.event_history;
        rows.remove(ceased);
        rows.insert(
            ceased,
            CommittedEvent::PrepareCopyCeasedV1 {
                stack_item_id: emeritus_identity,
            },
        )
        .unwrap();
        altered
    };
    // Every other row keeps its position.
    let late = |state: &GameState| {
        let mut altered = r9_unrelated_row_v1(state, ceased);
        altered
            .engine
            .event_history
            .push(CommittedEvent::PrepareCopyCeasedV1 {
                stack_item_id: copy_identity,
            })
            .unwrap();
        altered
    };
    let finished = reanimated_v1(&game, actor, paid);
    let mut wrong = Vec::new();
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            (
                "the copy's cessation replaced by an unrelated row",
                &|state| r9_unrelated_row_v1(state, ceased),
            ),
            (
                "the copy's cessation naming Emeritus of Ideation's cast",
                &renamed,
            ),
            (
                "the copy's cessation recorded only after the Metamorph's copy entry",
                &late,
            ),
            (
                "Necromancy's published cast replaced by an unrelated row",
                &|state| r9_unrelated_row_v1(state, necro_cast),
            ),
        ],
    );
    finished_b21_verdict_v1(&mut wrong, &format!("{label}: under B21"), actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 13d of PR #1173 (rulings 1600-1609): at `player`'s priority, with
/// `waiting` holding and `spell` on the stack, `player` casts Spellstutter
/// Sprite; once it enters, its trigger targets `spell` and counters it.
/// Plays on to a priority with `waiting` holding again, the Sprite on the
/// battlefield and neither `spell` nor any item of the Sprite's on the
/// stack. Returns the Sprite and the legal targets its trigger offered
/// (none if no choice was asked).
fn sprite_counters_spell_v1(
    game: &mut GameState,
    player: PlayerId,
    waiting: impl Fn(&GameState) -> bool,
    spell: ObjectId,
) -> (ObjectId, Vec<Target>) {
    let on_stack =
        |state: &GameState, source: ObjectId| state.stack.iter().any(|item| item.source == source);
    run_until_v1(
        game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player: priority, .. } if *priority == player)
                && waiting(state)
                && on_stack(state, spell)
        },
        |_, _| None,
    );
    let sprite = put(game, player, "Spellstutter Sprite", Zone::Hand);
    add_mana_v1(game, player, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    cast_v1(game, sprite, &[]);
    let offered = std::cell::RefCell::new(Vec::new());
    run_until_v1(
        game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && waiting(state)
                && state.objects.get(sprite).zone == Zone::Battlefield
                && !on_stack(state, sprite)
                && !on_stack(state, spell)
        },
        |_, decision| match decision {
            Decision::ChooseTargets {
                spell: source,
                legal_targets,
                ..
            } if *source == sprite => {
                *offered.borrow_mut() = legal_targets.clone();
                Some(Action::ChooseTarget(Target::Object(spell)))
            }
            _ => None,
        },
    );
    (sprite, offered.into_inner())
}

/// Round 13e of PR #1173 (rulings 1610-1619): as `sprite_counters_spell_v1`
/// for `player`'s Sprite, and once its trigger, aimed at `spell`, waits on
/// top at `responder`'s priority, `respond` casts a spell there, which
/// completes before the trigger resolves.
fn sprite_answered_v1(
    game: &mut GameState,
    (player, responder): (PlayerId, PlayerId),
    waiting: impl Fn(&GameState) -> bool,
    spell: ObjectId,
    respond: impl FnOnce(&mut GameState),
) -> (ObjectId, Vec<Target>) {
    let on_stack =
        |state: &GameState, source: ObjectId| state.stack.iter().any(|item| item.source == source);
    run_until_v1(
        game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player: priority, .. } if *priority == player)
                && waiting(state)
                && on_stack(state, spell)
        },
        |_, _| None,
    );
    let sprite = put(game, player, "Spellstutter Sprite", Zone::Hand);
    add_mana_v1(game, player, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    cast_v1(game, sprite, &[]);
    let offered = std::cell::RefCell::new(Vec::new());
    run_until_v1(
        game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { player: priority, .. } if *priority == responder)
                && state.stack.last().is_some_and(|item| {
                    item.source == sprite
                        && item.kind == crate::state::StackItemKind::TriggeredAbility
                })
                && on_stack(state, spell)
        },
        |_, decision| match decision {
            Decision::ChooseTargets {
                spell: source,
                legal_targets,
                ..
            } if *source == sprite => {
                *offered.borrow_mut() = legal_targets.clone();
                Some(Action::ChooseTarget(Target::Object(spell)))
            }
            _ => None,
        },
    );
    respond(game);
    run_until_v1(
        game,
        |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && waiting(state)
                && state.objects.get(sprite).zone == Zone::Battlefield
                && !on_stack(state, sprite)
                && !on_stack(state, spell)
        },
        |_, _| None,
    );
    (sprite, offered.into_inner())
}

/// Round 13e: `responder` casts `answer` at its priority: Dark Ritual, or
/// Lightning Bolt at `bolt_target`.
fn r13e_answer_v1(
    game: &mut GameState,
    responder: PlayerId,
    answer: R13eAnswerV1,
    bolt_target: Option<ObjectId>,
) {
    match answer {
        R13eAnswerV1::Ritual => {
            let ritual = put(game, responder, "Dark Ritual", Zone::Hand);
            add_mana_v1(game, responder, &[(ManaColor::B, 1)]);
            cast_v1(game, ritual, &[]);
        }
        R13eAnswerV1::Bolt => {
            let target = bolt_target.expect("the Bolt's Gurmag Angler");
            let bolt = put(game, responder, "Lightning Bolt", Zone::Hand);
            add_mana_v1(game, responder, &[(ManaColor::R, 1)]);
            cast_v1(game, bolt, &[Target::Object(target)]);
        }
    }
}

/// Round 13e: the rows of the completed response `answer` by `responder` to
/// the Sprite's trigger, by position: its first published cast after the
/// trigger's target row `targeted` and its one move, from the stack to the
/// graveyard, before the counter at `countered`; for Lightning Bolt also
/// its `Targeted` row naming `bolt_target`, before that move. No step
/// boundary from `targeted` to `countered`, and no other cast, move off the
/// stack or move off the battlefield there.
fn r13e_response_rows_v1(
    game: &GameState,
    responder: PlayerId,
    (answer, bolt_target): (R13eAnswerV1, Option<ObjectId>),
    (targeted, countered): (usize, usize),
) -> (usize, usize, Option<usize>) {
    let history = &game.engine.event_history;
    let name = match answer {
        R13eAnswerV1::Ritual => "Dark Ritual",
        R13eAnswerV1::Bolt => "Lightning Bolt",
    };
    let (cast, response) = (targeted + 1..countered)
        .find_map(|at| match history.get(at) {
            Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if receipt.controller == responder
                    && game.objects.get(receipt.spell).name == name =>
            {
                Some((at, receipt.spell))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name}'s cast answering the trigger"));
    let [left] = r9e_moves_v1(game, response, 0..history.len())[..] else {
        panic!("{name} left the stack once")
    };
    assert!(matches!(
        history.get(left),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Graveyard,
            ..
        })
    ));
    assert!(cast < left && left < countered);
    let aimed = bolt_target.map(|target| {
        let aimed = (targeted + 1..left)
            .find(|&at| {
                matches!(history.get(at),
                    Some(CommittedEvent::Targeted { target: named, .. }) if *named == target)
            })
            .expect("the Bolt's target row");
        assert_eq!(
            game.objects.get(target).zone,
            Zone::Battlefield,
            "the Angler survived"
        );
        aimed
    });
    let casts = (targeted + 1..countered)
        .filter(|&at| {
            matches!(
                history.get(at),
                Some(CommittedEvent::PublishedCastIdentityV1 { .. })
            )
        })
        .count();
    assert_eq!(casts, 1, "one response");
    assert!(!history[targeted + 1..countered].iter().any(|row| {
        crate::copy_entry_v1::is_step_boundary(row)
            || matches!(
                row,
                CommittedEvent::ZoneChange {
                    from: Zone::Battlefield,
                    ..
                }
            )
    }));
    (cast, left, aimed)
}

/// Round 13e: the verdicts on `game`'s Metamorph copying the paid copy
/// `paid`, labelled `label`, with the Sprite trigger's target row at
/// `targeted` and the response's move off the stack at `left` (its target
/// row at `aimed`, for Lightning Bolt). Held: the genuine game, and the
/// response's move removed and restored. Refused: the Sprite trigger's
/// target row moved after the response's move (the trigger then aimed only
/// once the response had left, no longer bound to the Sprite's entry); the
/// response's move replaced by an unrelated row (the response never
/// completing); Lightning Bolt's target row naming the Sprite instead of
/// the Angler; and the published cast at `cast` replaced by an unrelated
/// row (`what`). Then the B21 rebuild.
fn r13e_verdicts_v1(
    wrong: &mut Vec<String>,
    label: &str,
    (game, actor, paid, sprite): (&GameState, PlayerId, ObjectId, ObjectId),
    (targeted, left, aimed): (usize, usize, Option<usize>),
    (what, cast): (&str, usize),
) {
    let original = serde_json::to_value(game.engine.event_history.get(left).unwrap()).unwrap();
    let at_sprite = |state: &GameState| match aimed {
        Some(aimed) => with_history_row_v1(state, aimed, |row| {
            row["Targeted"]["target"] = serde_json::to_value(sprite).unwrap();
        }),
        None => state.clone(),
    };
    let late = |state: &GameState| with_history_row_moved_v1(state, targeted, left);
    let unfinished = |state: &GameState| r9_unrelated_row_v1(state, left);
    let uncast = |state: &GameState| r9_unrelated_row_v1(state, cast);
    let finished = reanimated_v1(game, actor, paid);
    let edits: [GameEditV1<'_>; 4] = [
        (
            "the Sprite trigger's target row moved after the response's move off the stack",
            &late,
        ),
        (
            "the response's move off the stack replaced by an unrelated row",
            &unfinished,
        ),
        (what, &uncast),
        ("Lightning Bolt's target row naming the Sprite", &at_sprite),
    ];
    let edits = if aimed.is_some() {
        &edits[..]
    } else {
        &edits[..3]
    };
    finished_verdicts_v1(wrong, label, &finished, edits);
    let restored_label = format!("{label}: the response's move off the stack removed and restored");
    match &finished {
        Ok(done) => {
            let restored = with_history_row_v1(&r9_unrelated_row_v1(done, left), left, |row| {
                *row = original.clone();
            });
            verdict_v1(wrong, &restored_label, &restored, false);
        }
        Err(reason) => {
            let line = format!("WRONG {restored_label}: not reached: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }
    finished_b21_verdict_v1(wrong, &format!("{label}: under B21"), actor, &finished);
}

/// Round 13d: the first published cast by `controller` of a spell named
/// `name`, by history position: its row, the spell, its cast identity and
/// the stack incarnation it was cast to.
fn r13d_cast_v1(
    game: &GameState,
    controller: PlayerId,
    name: &str,
) -> (usize, ObjectId, crate::ids::StackItemId, u32) {
    let history = &game.engine.event_history;
    (0..history.len())
        .find_map(|at| match history.get(at) {
            Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                if receipt.controller == controller
                    && game.objects.get(receipt.spell).name == name =>
            {
                Some((
                    at,
                    receipt.spell,
                    receipt.stack_item_id,
                    receipt.stack_zone_change_count,
                ))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name}'s published cast"))
}

/// Round 13d: the rows of the Sprite's counter of `spell` (cast with the
/// identity `identity` to its stack incarnation `generation`), by position:
/// the Sprite's one move, from the stack onto the battlefield under
/// `controller`; the first `Targeted` row after it, of `controller`, naming
/// exactly that incarnation; and that incarnation's departure after it,
/// with no zone change, cast, publication or step boundary between. A
/// prepared copy ceases by its cast identity with no move of its card off
/// the stack; a card moves from the stack to the graveyard.
fn r13d_counter_rows_v1(
    game: &GameState,
    controller: PlayerId,
    sprite: ObjectId,
    spell: (ObjectId, crate::ids::StackItemId, u32),
    prepared: bool,
) -> (usize, usize, usize) {
    let (sprite_entry, targeted, countered) =
        sprite_counter_rows_v1(game, controller, sprite, spell, prepared);
    let history = &game.engine.event_history;
    assert!(!history[targeted + 1..countered].iter().any(|row| {
        matches!(
            row,
            CommittedEvent::ZoneChange { .. }
                | CommittedEvent::PublishedCastIdentityV1 { .. }
                | CommittedEvent::SpellCast { .. }
                | CommittedEvent::CopyProducerAbilityPublishedV1 { .. }
        ) || crate::copy_entry_v1::is_step_boundary(row)
    }));
    (sprite_entry, targeted, countered)
}

/// Rounds 13d and 13e: as `r13d_counter_rows_v1`, whatever lies between the
/// target row and the counter.
fn sprite_counter_rows_v1(
    game: &GameState,
    controller: PlayerId,
    sprite: ObjectId,
    (spell, identity, generation): (ObjectId, crate::ids::StackItemId, u32),
    prepared: bool,
) -> (usize, usize, usize) {
    let history = &game.engine.event_history;
    let [sprite_entry] = r9e_moves_v1(game, sprite, 0..history.len())[..] else {
        panic!("the Sprite entered once")
    };
    assert!(matches!(
        history.get(sprite_entry),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Battlefield,
            controller_before,
            ..
        }) if *controller_before == controller
    ));
    let targeted = (sprite_entry + 1..history.len())
        .find(|&at| matches!(history.get(at), Some(CommittedEvent::Targeted { .. })))
        .expect("the Sprite trigger's target row");
    assert!(
        matches!(
            history.get(targeted),
            Some(CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_controller,
                ..
            }) if *target == spell
                && *target_zone_change_count == generation
                && *targeting_controller == controller
        ),
        "the target row binds the earlier spell's stack incarnation: {:?}",
        history.get(targeted)
    );
    let left_stack: Vec<usize> = (0..history.len())
        .filter(|&at| {
            matches!(history.get(at),
                Some(CommittedEvent::ZoneChange { object, from: Zone::Stack, .. }) if *object == spell)
        })
        .collect();
    let countered = if prepared {
        assert!(
            left_stack.is_empty(),
            "the copy's card moved: {left_stack:?}"
        );
        (0..history.len())
            .find(|&at| {
                matches!(history.get(at),
                    Some(CommittedEvent::PrepareCopyCeasedV1 { stack_item_id })
                        if *stack_item_id == identity)
            })
            .expect("the copy ceased by its cast identity")
    } else {
        let &[gone] = left_stack.as_slice() else {
            panic!("one move off the stack: {left_stack:?}")
        };
        assert!(matches!(
            history.get(gone),
            Some(CommittedEvent::ZoneChange {
                to: Zone::Graveyard,
                ..
            })
        ));
        gone
    };
    assert!(targeted < countered);
    (sprite_entry, targeted, countered)
}

/// Round 13d: the verdicts on `game`'s Metamorph copying the paid copy
/// `paid`, labelled `label`. Held: the genuine game, and the Sprite
/// trigger's `Targeted` row at `targeted` removed and restored. Refused:
/// that row replaced by an unrelated row (missing), naming the countered
/// card's next incarnation (wrong), or moved after the counter at
/// `countered` (mistimed), and the published cast at `cast` replaced by an
/// unrelated row (`what`). Then the B21 rebuild.
fn r13d_verdicts_v1(
    wrong: &mut Vec<String>,
    label: &str,
    (game, actor, paid): (&GameState, PlayerId, ObjectId),
    (targeted, countered): (usize, usize),
    (what, cast): (&str, usize),
) {
    let original = serde_json::to_value(game.engine.event_history.get(targeted).unwrap()).unwrap();
    let other_incarnation = |state: &GameState| {
        with_history_row_v1(state, targeted, |row| {
            let named = &mut row["Targeted"]["target_zone_change_count"];
            if let Some(generation) = named.as_u64() {
                *named = (generation + 1).into();
            }
        })
    };
    let finished = reanimated_v1(game, actor, paid);
    finished_verdicts_v1(
        wrong,
        label,
        &finished,
        &[
            (
                "the Sprite trigger's target row replaced by an unrelated row",
                &|state| r9_unrelated_row_v1(state, targeted),
            ),
            (
                "the Sprite trigger's target row naming the countered card's next incarnation",
                &other_incarnation,
            ),
            (
                "the Sprite trigger's target row moved after the counter",
                &|state| with_history_row_moved_v1(state, targeted, countered),
            ),
            (what, &|state| r9_unrelated_row_v1(state, cast)),
        ],
    );
    let restored_label = format!("{label}: the Sprite trigger's target row removed and restored");
    match &finished {
        Ok(done) => {
            let restored =
                with_history_row_v1(&r9_unrelated_row_v1(done, targeted), targeted, |row| {
                    *row = original.clone();
                });
            verdict_v1(wrong, &restored_label, &restored, false);
        }
        Err(reason) => {
            let line = format!("WRONG {restored_label}: not reached: {reason}");
            println!("{line}");
            wrong.push(line);
        }
    }
    finished_b21_verdict_v1(wrong, &format!("{label}: under B21"), actor, &finished);
}

/// Round 13d of PR #1173 (rulings 1600-1609): the direct returning R9L game
/// (`R9lRouteV1::SpriteBelow`). The actor casts an earlier spell (the
/// prepared Ancestral Recall, or Dark Ritual), then Necromancy above it as
/// though it had flash, and aims the trigger at the opponent's Image. The
/// opponent's Spellstutter Sprite enters above the waiting trigger and its
/// trigger counters the earlier spell, its only legal target. Necromancy
/// then returns the Image as the actor's land, its only landfall, which
/// pays for the copy of the Elves, and Necromancy and the Image both
/// depart, so no record binds the return.
///
/// - Facts, by history position only: the earlier spell's cast, then
///   Necromancy's cast and entry, then the Sprite's cast and entry, its
///   trigger's `Targeted` row binding exactly the earlier spell's stack
///   incarnation, the counter, the return, and both departures under the
///   actor, in one step; one paid copy after the return.
/// - Verdicts: `r13d_verdicts_v1`.
fn r13d_departed_necromancy_v1(prepared: bool, label: &str) {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let (settled, [image, necro]) = r9l_game_v1(actor, true, R9lRouteV1::SpriteBelow(prepared));
    let game =
        settled.expect("the Sprite countered the earlier spell and Necromancy returned the Image");
    let history = &game.engine.event_history;
    let moves = |id| r9e_moves_v1(&game, id, 0..history.len());
    let [entry, left] = moves(image)[..] else {
        panic!("the Image entered and left")
    };
    let [entered, departed] = moves(necro)[..] else {
        panic!("Necromancy entered and left")
    };
    assert!(entered < entry && entry < departed && departed < left);
    assert!(game
        .eternal_v1
        .as_ref()
        .unwrap()
        .c5c
        .necromancies
        .is_empty());
    assert!(matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Graveyard,
            to: Zone::Battlefield,
            controller_before,
            ..
        }) if *controller_before == opponent
    ));
    for at in [departed, left] {
        assert!(matches!(history.get(at), Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield, controller_before, ..
        }) if *controller_before == actor));
    }
    let below_name = if prepared {
        "Ancestral Recall"
    } else {
        "Dark Ritual"
    };
    let (below_cast, below, below_identity, below_generation) =
        r13d_cast_v1(&game, actor, below_name);
    let (necro_cast, necro_spell, ..) = r13d_cast_v1(&game, actor, "Necromancy");
    let (sprite_cast, sprite, ..) = r13d_cast_v1(&game, opponent, "Spellstutter Sprite");
    assert_eq!(necro_spell, necro);
    let (sprite_entry, targeted, countered) = r13d_counter_rows_v1(
        &game,
        opponent,
        sprite,
        (below, below_identity, below_generation),
        prepared,
    );
    assert!(
        below_cast < necro_cast
            && necro_cast < entered
            && entered < sprite_cast
            && sprite_cast < sprite_entry
            && countered < entry
    );
    assert!(!history[necro_cast..=left]
        .iter()
        .any(crate::copy_entry_v1::is_step_boundary));
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid Elves copy: {receipts:?}")
    };
    assert!(entry < created);
    let mut wrong = Vec::new();
    r13d_verdicts_v1(
        &mut wrong,
        label,
        (&game, actor, paid),
        (targeted, countered),
        (
            "Necromancy's published cast replaced by an unrelated row",
            necro_cast,
        ),
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 13d: the prepared Ancestral Recall below Necromancy.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13d_eternal_sprite_counters_prepared_recall_below_necromancy() {
    r13d_departed_necromancy_v1(
        true,
        "R13d Sprite countered the prepared Recall below Necromancy",
    );
}

/// Round 13d: Dark Ritual below Necromancy, the physical case.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13d_eternal_sprite_counters_ritual_below_necromancy() {
    r13d_departed_necromancy_v1(false, "R13d Sprite countered Dark Ritual below Necromancy");
}

/// Round 13d of PR #1173 (rulings 1600-1609): the zero-value Reanimate game
/// of `r10a_reanimated_arbor_v1` (from hand), with Reanimate waiting above
/// an earlier spell of `actor`'s (`prepared`: Emeritus of Ideation's
/// prepared Ancestral Recall; otherwise Dark Ritual). `actor`'s Teferi,
/// Time Raveler (+1) lets it cast Reanimate as though it had flash above
/// that spell. Teferi's static keeps the opponent to sorcery timing, so
/// `actor`'s own Spellstutter Sprite enters above Reanimate and its trigger
/// counters the earlier spell (Reanimate, also of mana value one, is the
/// other legal target). Reanimate then returns the opponent's Arbor under
/// `actor` and Lightning Bolt kills it. Returns the game, or why there is
/// none, the Arbor and Reanimate.
fn r13d_reanimate_above_v1(
    actor: PlayerId,
    prepared: bool,
) -> (Result<GameState, String>, [ObjectId; 2]) {
    let (game, [arbor, reanimate, _]) = reanimate_above_sprite_v1(actor, prepared, None);
    (game, [arbor, reanimate])
}

/// Rounds 13d and 13e: the game of `r13d_reanimate_above_v1`; with an
/// `answer` (round 13e, rulings 1610-1619), once the Sprite's trigger waits
/// on top `actor` answers it with that spell, which completes before the
/// trigger resolves (Lightning Bolt at the opponent's Gurmag Angler, which
/// survives). Returns the game, or why there is none, the Arbor, Reanimate
/// and the Angler (or the Arbor again, with no Bolt).
fn reanimate_above_sprite_v1(
    actor: PlayerId,
    prepared: bool,
    answer: Option<R13eAnswerV1>,
) -> (Result<GameState, String>, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    let arbor = put(&mut state, opponent, "Dryad Arbor", Zone::Graveyard);
    let teferi = put(&mut state, actor, "Teferi, Time Raveler", Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, teferi, 4);
    let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
    let emeritus = prepared.then(|| put(&mut state, actor, "Emeritus of Ideation", Zone::Hand));
    let bolt_target = (answer == Some(R13eAnswerV1::Bolt))
        .then(|| put(&mut state, opponent, "Gurmag Angler", Zone::Battlefield));
    let departed = continued_v1(&state, |state| {
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
        act_v1(state, Action::CastSpell(nantuko));
        assert!(matches!(next_v1(state), Decision::ChooseSpellMode { .. }));
        act_v1(state, Action::ChooseSpellMode(1));
        settle_choosing_v1(state, Some(elves));
        // Teferi's +1: sorceries as though they had flash until the next turn.
        activate_v1(state, teferi, 0, &[]);
        settle_choosing_v1(state, None);
        if !crate::eternal_legacy_e8a_v1::statics::sorceries_have_flash(state, actor) {
            return Err("setup: Teferi's +1 gave no sorcery flash".into());
        }
        let spell = match emeritus {
            Some(emeritus) => {
                add_mana_v1(state, actor, &[(ManaColor::U, 2), (ManaColor::C, 3)]);
                cast_v1(state, emeritus, &[]);
                settle_choosing_v1(state, None);
                let Some(copy) = state
                    .exile
                    .iter()
                    .copied()
                    .find(|&id| state.objects.get(id).name == "Ancestral Recall")
                else {
                    return Err("setup: Emeritus of Ideation entered unprepared".into());
                };
                add_mana_v1(state, actor, &[(ManaColor::U, 1)]);
                cast_v1(state, copy, &[Target::Player(actor)]);
                copy
            }
            None => {
                let ritual = put(state, actor, "Dark Ritual", Zone::Hand);
                add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
                cast_v1(state, ritual, &[]);
                ritual
            }
        };
        let on_top = |state: &GameState, source: ObjectId| {
            state.stack.last().is_some_and(|item| item.source == source)
        };
        run_until_v1(
            state,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && on_top(state, spell)
            },
            |_, _| None,
        );
        add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
        cast_v1(state, reanimate, &[Target::Object(arbor)]);
        let reanimate_on_top = |state: &GameState| on_top(state, reanimate);
        let (_, offered) = match answer {
            Some(answer) => {
                sprite_answered_v1(state, (actor, actor), reanimate_on_top, spell, |state| {
                    r13e_answer_v1(state, actor, answer, bolt_target)
                })
            }
            None => sprite_counters_spell_v1(state, actor, reanimate_on_top, spell),
        };
        if !offered.is_empty()
            && !(offered.contains(&Target::Object(spell))
                && offered.contains(&Target::Object(reanimate)))
        {
            return Err(format!("setup: the Sprite's trigger offered {offered:?}"));
        }
        add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        settle_choosing_v1(state, None);
        let live = state.objects.get(arbor);
        if live.zone != Zone::Battlefield || live.controller != actor {
            return Err(format!(
                "setup: the Arbor {:?} under {:?} after Reanimate",
                live.zone, live.controller
            ));
        }
        let bolt = put(state, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(state, actor, &[(ManaColor::R, 1)]);
        cast_v1(state, bolt, &[Target::Object(arbor)]);
        settle_choosing_v1(state, None);
        let live = state.objects.get(arbor);
        if live.zone != Zone::Graveyard || live.controller != opponent {
            return Err(format!(
                "setup: the Arbor {:?} under {:?} after Lightning Bolt",
                live.zone, live.controller
            ));
        }
        Ok(())
    });
    (departed, [arbor, reanimate, bolt_target.unwrap_or(arbor)])
}

/// Round 13d: the facts and verdicts of `r13d_reanimate_above_v1`, where
/// `completed_responses_v1` reads the responses to the zero-value return.
/// Facts, by history position only: the earlier spell's cast, Reanimate's
/// cast, the Sprite's cast and entry, its trigger's `Targeted` row binding
/// exactly the earlier spell's stack incarnation, the counter, the Arbor's
/// return from the opponent's graveyard, Reanimate's move to the graveyard,
/// no life loss, one paid copy, then the Arbor's death under the actor.
/// Verdicts: `r13d_verdicts_v1`.
fn r13d_reanimate_v1(prepared: bool, label: &str) {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let (result, [arbor, reanimate]) = r13d_reanimate_above_v1(actor, prepared);
    let game =
        result.expect("the Sprite countered the earlier spell and Reanimate returned the Arbor");
    let history = &game.engine.event_history;
    let moves = |id| r9e_moves_v1(&game, id, 0..history.len());
    let [entry, killed] = moves(arbor)[..] else {
        panic!("the Arbor entered and died")
    };
    assert!(matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Graveyard,
            to: Zone::Battlefield,
            controller_before,
            ..
        }) if *controller_before == opponent
    ));
    assert!(matches!(
        history.get(killed),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield,
            to: Zone::Graveyard,
            controller_before,
            ..
        }) if *controller_before == actor
    ));
    let below_name = if prepared {
        "Ancestral Recall"
    } else {
        "Dark Ritual"
    };
    let (below_cast, below, below_identity, below_generation) =
        r13d_cast_v1(&game, actor, below_name);
    let (reanimate_cast, reanimate_spell, ..) = r13d_cast_v1(&game, actor, "Reanimate");
    let (sprite_cast, sprite, ..) = r13d_cast_v1(&game, actor, "Spellstutter Sprite");
    assert_eq!(reanimate_spell, reanimate);
    let (sprite_entry, targeted, countered) = r13d_counter_rows_v1(
        &game,
        actor,
        sprite,
        (below, below_identity, below_generation),
        prepared,
    );
    let [resolved] = moves(reanimate)[..] else {
        panic!("Reanimate left the stack once")
    };
    assert!(matches!(
        history.get(resolved),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Graveyard,
            ..
        })
    ));
    assert!(
        below_cast < reanimate_cast
            && reanimate_cast < sprite_cast
            && sprite_cast < sprite_entry
            && countered < entry
            && entry < resolved
    );
    assert!(!history
        .iter()
        .any(|row| matches!(row, CommittedEvent::LifeLoss { .. })));
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid Elves copy: {receipts:?}")
    };
    assert!(resolved < created && created < killed);
    let mut wrong = Vec::new();
    r13d_verdicts_v1(
        &mut wrong,
        label,
        (&game, actor, paid),
        (targeted, countered),
        (
            "Reanimate's published cast replaced by an unrelated row",
            reanimate_cast,
        ),
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 13d: the prepared Ancestral Recall below Reanimate.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13d_eternal_sprite_counters_prepared_recall_below_reanimate() {
    r13d_reanimate_v1(
        true,
        "R13d Sprite countered the prepared Recall below Reanimate",
    );
}

/// Round 13d: Dark Ritual below Reanimate, the physical case.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13d_eternal_sprite_counters_ritual_below_reanimate() {
    r13d_reanimate_v1(false, "R13d Sprite countered Dark Ritual below Reanimate");
}

/// Round 13e of PR #1173 (rulings 1610-1619): the R13d game with the
/// prepared Ancestral Recall below Necromancy
/// (`R9lRouteV1::SpriteAnswered`). Once the owner's Sprite trigger waits on
/// top, aimed at the copy, the actor answers it with `answer` (Dark Ritual,
/// or Lightning Bolt at the owner's Gurmag Angler, which survives). The
/// answer resolves first; the trigger then counters the copy, and
/// Necromancy returns the Image as in R13d.
///
/// - Facts, by history position only: the R13d facts, except that between
///   the trigger's target row and the counter lie the answer's one cast, its
///   move to the graveyard and, for the Bolt, its own target row
///   (`r13e_response_rows_v1`).
/// - Verdicts: `r13e_verdicts_v1`.
fn r13e_departed_necromancy_v1(answer: R13eAnswerV1, label: &str) {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let (settled, [image, necro]) = r9l_game_v1(actor, true, R9lRouteV1::SpriteAnswered(answer));
    let game = settled.expect("the Sprite countered the prepared Recall after the answer");
    let history = &game.engine.event_history;
    let moves = |id| r9e_moves_v1(&game, id, 0..history.len());
    let [entry, left] = moves(image)[..] else {
        panic!("the Image entered and left")
    };
    let [entered, departed] = moves(necro)[..] else {
        panic!("Necromancy entered and left")
    };
    assert!(entered < entry && entry < departed && departed < left);
    assert!(game
        .eternal_v1
        .as_ref()
        .unwrap()
        .c5c
        .necromancies
        .is_empty());
    assert!(matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Graveyard,
            to: Zone::Battlefield,
            controller_before,
            ..
        }) if *controller_before == opponent
    ));
    for at in [departed, left] {
        assert!(matches!(history.get(at), Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield, controller_before, ..
        }) if *controller_before == actor));
    }
    let (below_cast, below, below_identity, below_generation) =
        r13d_cast_v1(&game, actor, "Ancestral Recall");
    let (necro_cast, necro_spell, ..) = r13d_cast_v1(&game, actor, "Necromancy");
    let (sprite_cast, sprite, ..) = r13d_cast_v1(&game, opponent, "Spellstutter Sprite");
    assert_eq!(necro_spell, necro);
    let (sprite_entry, targeted, countered) = sprite_counter_rows_v1(
        &game,
        opponent,
        sprite,
        (below, below_identity, below_generation),
        true,
    );
    let angler = game.players[opponent.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| game.objects.get(object).name == "Gurmag Angler");
    let bolt_target = (answer == R13eAnswerV1::Bolt).then(|| angler.expect("the Angler"));
    let (response_cast, response_left, aimed) =
        r13e_response_rows_v1(&game, actor, (answer, bolt_target), (targeted, countered));
    assert!(
        below_cast < necro_cast
            && necro_cast < entered
            && entered < sprite_cast
            && sprite_cast < sprite_entry
            && targeted < response_cast
            && response_left < countered
            && countered < entry
    );
    assert!(!history[necro_cast..=left]
        .iter()
        .any(crate::copy_entry_v1::is_step_boundary));
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid Elves copy: {receipts:?}")
    };
    assert!(entry < created);
    let mut wrong = Vec::new();
    r13e_verdicts_v1(
        &mut wrong,
        label,
        (&game, actor, paid, sprite),
        (targeted, response_left, aimed),
        (
            "Necromancy's published cast replaced by an unrelated row",
            necro_cast,
        ),
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 13e: Dark Ritual answering the Sprite's trigger, below
/// Necromancy.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13e_eternal_ritual_answers_sprite_below_necromancy() {
    r13e_departed_necromancy_v1(
        R13eAnswerV1::Ritual,
        "R13e Dark Ritual answered the Sprite below Necromancy",
    );
}

/// Round 13e: Lightning Bolt at the owner's Gurmag Angler answering the
/// Sprite's trigger, below Necromancy.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13e_eternal_bolt_answers_sprite_below_necromancy() {
    r13e_departed_necromancy_v1(
        R13eAnswerV1::Bolt,
        "R13e Lightning Bolt answered the Sprite below Necromancy",
    );
}

/// Round 13e of PR #1173 (rulings 1610-1619): the R13d zero-value
/// Reanimate game with the prepared Ancestral Recall below Reanimate
/// (`reanimate_above_sprite_v1`). Once the actor's Sprite trigger waits on
/// top, aimed at the copy, the actor answers it with `answer` (Dark Ritual,
/// or Lightning Bolt at the opponent's Gurmag Angler, which survives). The
/// answer resolves first; the trigger then counters the copy, and Reanimate
/// returns the Arbor as in R13d.
///
/// - Facts, by history position only: the R13d facts, except that between
///   the trigger's target row and the counter lie the answer's one cast, its
///   move to the graveyard and, for the Bolt, its own target row
///   (`r13e_response_rows_v1`).
/// - Verdicts: `r13e_verdicts_v1`.
fn r13e_reanimate_v1(answer: R13eAnswerV1, label: &str) {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let (result, [arbor, reanimate, angler]) = reanimate_above_sprite_v1(actor, true, Some(answer));
    let game = result.expect("the Sprite countered the prepared Recall after the answer");
    let history = &game.engine.event_history;
    let moves = |id| r9e_moves_v1(&game, id, 0..history.len());
    let [entry, killed] = moves(arbor)[..] else {
        panic!("the Arbor entered and died")
    };
    assert!(matches!(
        history.get(entry),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Graveyard,
            to: Zone::Battlefield,
            controller_before,
            ..
        }) if *controller_before == opponent
    ));
    assert!(matches!(
        history.get(killed),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Battlefield,
            to: Zone::Graveyard,
            controller_before,
            ..
        }) if *controller_before == actor
    ));
    let (below_cast, below, below_identity, below_generation) =
        r13d_cast_v1(&game, actor, "Ancestral Recall");
    let (reanimate_cast, reanimate_spell, ..) = r13d_cast_v1(&game, actor, "Reanimate");
    let (sprite_cast, sprite, ..) = r13d_cast_v1(&game, actor, "Spellstutter Sprite");
    assert_eq!(reanimate_spell, reanimate);
    let (sprite_entry, targeted, countered) = sprite_counter_rows_v1(
        &game,
        actor,
        sprite,
        (below, below_identity, below_generation),
        true,
    );
    let bolt_target = (answer == R13eAnswerV1::Bolt).then_some(angler);
    let (response_cast, response_left, aimed) =
        r13e_response_rows_v1(&game, actor, (answer, bolt_target), (targeted, countered));
    let [resolved] = moves(reanimate)[..] else {
        panic!("Reanimate left the stack once")
    };
    assert!(matches!(
        history.get(resolved),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Graveyard,
            ..
        })
    ));
    assert!(
        below_cast < reanimate_cast
            && reanimate_cast < sprite_cast
            && sprite_cast < sprite_entry
            && targeted < response_cast
            && response_left < countered
            && countered < entry
            && entry < resolved
    );
    assert!(!history
        .iter()
        .any(|row| matches!(row, CommittedEvent::LifeLoss { .. })));
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid Elves copy: {receipts:?}")
    };
    assert!(resolved < created && created < killed);
    let mut wrong = Vec::new();
    r13e_verdicts_v1(
        &mut wrong,
        label,
        (&game, actor, paid, sprite),
        (targeted, response_left, aimed),
        (
            "Reanimate's published cast replaced by an unrelated row",
            reanimate_cast,
        ),
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 13e: Dark Ritual answering the Sprite's trigger, below
/// Reanimate.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13e_eternal_ritual_answers_sprite_below_reanimate() {
    r13e_reanimate_v1(
        R13eAnswerV1::Ritual,
        "R13e Dark Ritual answered the Sprite below Reanimate",
    );
}

/// Round 13e: Lightning Bolt at the opponent's Gurmag Angler answering the
/// Sprite's trigger, below Reanimate.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round13e_eternal_bolt_answers_sprite_below_reanimate() {
    r13e_reanimate_v1(
        R13eAnswerV1::Bolt,
        "R13e Lightning Bolt answered the Sprite below Reanimate",
    );
}

#[test]
fn flat_v9_round11_eternal_guide_before_bound_necromancy() {
    opposing_necromancy_response_v1(&[(true, false), (true, true)], true);
}

/// A response that leaves the stack before the zero-value return does
/// not supply the landfall. Losing its departure leaves it above Reanimate.
#[test]
fn flat_v9_round10_eternal_ritual_before_zero_value_return() {
    let actor = PlayerId::P0;
    let (result, arbor) = r10a_reanimated_arbor_v1(actor, Zone::Hand, true);
    let game = result.expect("Arbor returned and departed after the paid copy");
    let history = &game.engine.event_history;
    let cast = |name: &str| {
        let definition = crate::card_def::card_id_by_name(name).unwrap();
        history
            .iter()
            .enumerate()
            .find_map(|(at, event)| match event {
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if receipt.controller == actor
                        && game.objects.get(receipt.spell).card_def == definition =>
                {
                    Some((at, receipt.spell))
                }
                _ => None,
            })
            .expect("the published cast")
    };
    let (start, reanimate) = cast("Reanimate");
    let (response, ritual) = cast("Dark Ritual");
    let moved = |card, origin, destination| {
        history
            .iter()
            .position(|event| {
                matches!(event, CommittedEvent::ZoneChange { object, from, to, .. }
                if *object == card && *from == origin && *to == destination)
            })
            .expect("the expected zone change")
    };
    let left = moved(ritual, Zone::Stack, Zone::Graveyard);
    let end = moved(reanimate, Zone::Stack, Zone::Graveyard);
    let entry = moved(arbor, Zone::Graveyard, Zone::Battlefield);
    assert!(start < response && response < left && left < entry && entry < end);
    assert!(!history[entry + 1..end]
        .iter()
        .any(|event| matches!(event, CommittedEvent::LifeLoss { .. })));
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("one paid Elves copy: {receipts:?}");
    };
    assert!(end < created);
    let mut wrong = Vec::new();
    finished_verdicts_v1(
        &mut wrong,
        "Ritual finished while Reanimate waited for the Arbor",
        &reanimated_v1(&game, actor, paid),
        &[
            ("unfinished response", &|game| {
                r9_unrelated_row_v1(game, left)
            }),
            ("unfinished return", &|game| r9_unrelated_row_v1(game, end)),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Rulings 1426-1436, finding 1: the reanimated Arbor game
/// (`r10a_reanimated_arbor_v1`).
/// - Zero value arbor facts: `r10a_arbor_facts_v1`, one diagnostic verdict
///   that never stops the test.
/// - Zero value arbor 1: the Metamorph copying the paid copy holds:
///   Reanimate's published cast, the Arbor's graveyard incarnation from that
///   cast to the entry, the spell's whole stay on the stack showing that
///   return alone and its move off the stack, with no life loss for a
///   creature card of mana value zero, put the Arbor onto the battlefield
///   under the actor's control, whatever the entry's `controller_before` and
///   the departed card's controller now.
/// - Zero value arbor 2 (refused): a life loss of 1 for the actor inserted
///   just before Reanimate leaves the stack, which no return of a card of
///   mana value zero writes.
/// - Zero value arbor 3 (refused): Reanimate's published cast under the
///   opponent's control.
/// - Zero value arbor 4 (refused): an unexplained Green Insect token for the
///   actor.
/// - Zero value arbor 5 (held): Reanimate's published cast rewritten
///   unchanged.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round10a_eternal_reanimate_zero_value_arbor() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    let (departed, arbor) = r10a_reanimated_arbor_v1(actor, Zone::Hand, false);
    let (evidence, line) = match &departed {
        Ok(game) => match r10a_arbor_facts_v1(game, actor, arbor) {
            Ok((cast_at, resolved, summary)) => (
                Some((cast_at, resolved)),
                format!("ok zero value arbor facts: {summary}"),
            ),
            Err(differs) => (
                None,
                format!("WRONG zero value arbor facts: facts differ: {differs}"),
            ),
        },
        Err(reason) => (
            None,
            format!("WRONG zero value arbor facts: not reached: {reason}"),
        ),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
    let finished = departed.and_then(|game| {
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, _)] = receipts.as_slice() else {
            return Err(format!("setup: one paid copy: {receipts:?}"));
        };
        reanimated_v1(&game, actor, paid)
    });
    finished_verdicts_v1(
        &mut wrong,
        "zero value arbor 1: Reanimate returned the opponent's Dryad Arbor with no life loss and \
         Lightning Bolt killed it, the Metamorph copying the paid copy",
        &finished,
        &[],
    );
    let loss: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_inserted_v1(
            game,
            at,
            serde_json::to_value(CommittedEvent::LifeLoss {
                player: actor,
                amount: 1,
            })
            .unwrap(),
        )
    };
    let opposing: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        with_history_row_v1(game, at, |row| {
            row["PublishedCastIdentityV1"]["receipt"]["controller"] =
                serde_json::to_value(opponent).unwrap();
        })
    };
    let unexplained: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        let mut altered = game.clone();
        crate::event::propose_and_commit(
            &mut altered,
            crate::event::ProposedEvent::create_token(insect_def, actor),
        );
        altered
    };
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| with_history_row_v1(game, at, |_| {});
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        evidence.map(|(_, resolved)| resolved),
        &[(
            "zero value arbor 2: a life loss of 1 for the actor inserted just before Reanimate \
             leaves the stack",
            loss,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        evidence.map(|(cast_at, _)| cast_at),
        &[
            (
                "zero value arbor 3: Reanimate's published cast under the opponent's control",
                opposing,
                true,
            ),
            (
                "zero value arbor 4: an unexplained Green Insect token for the actor",
                unexplained,
                true,
            ),
            (
                "zero value arbor 5: Reanimate's published cast rewritten unchanged",
                unchanged,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 10d of PR #1173 (rulings 1437-1444): Saheeli, Sublime Artificer is
/// cast, then her -2 makes `actor`'s Mind Stone a copy of its Llanowar
/// Elves, an artifact in addition. Returns the game, Mind Stone and the
/// plain Elves.
#[cfg(feature = "popular-202612-fixtures")]
fn r10d_saheeli_stone_v1(actor: PlayerId) -> (GameState, [ObjectId; 2]) {
    let mut state = ready_v1(actor);
    let saheeli = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
    let stone = put(&mut state, actor, "Mind Stone", Zone::Battlefield);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
    );
    cast_v1(&mut state, saheeli, &[]);
    settle_choosing_v1(&mut state, None);
    assert_eq!(state.objects.get(saheeli).zone, Zone::Battlefield);
    activate_v1(
        &mut state,
        saheeli,
        0,
        &[Target::Object(stone), Target::Object(elves)],
    );
    settle_choosing_v1(&mut state, None);
    assert_eq!(
        state.objects.get(stone).card_def,
        state.objects.get(elves).card_def,
        "Saheeli made Mind Stone a copy of Llanowar Elves"
    );
    (state, [stone, elves])
}

/// Round 10d: the facts of a receipt-free copy `token` of Llanowar Elves on
/// the battlefield: its definition, no receipt naming it, and either an
/// artifact by its installed added Artifact type alone (`artifact`) or no
/// artifact with nothing installed. A summary, or how they differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r10d_token_facts_v1(
    game: &GameState,
    token: ObjectId,
    artifact: bool,
) -> Result<String, String> {
    let live = game.objects.get(token);
    let installed = crate::eternal_cube_c8b_v1::current_copy_mods(game, live_link_v1(game, token))
        .unwrap_or_default();
    let expected = crate::eternal_cube_c8b_v1::C8bCopyModsV1 {
        added_artifact: artifact,
        ..Default::default()
    };
    let is_artifact = engine::object_has_type(game, token, crate::card_def::CardType::Artifact);
    if crate::card_def::card_id_by_name("Llanowar Elves") != Some(live.card_def)
        || !live.v4.is_token
        || live.zone != Zone::Battlefield
        || is_artifact != artifact
        || installed != expected
        || token_receipts_v1(game)
            .iter()
            .any(|&(_, named, _)| named == token)
    {
        return Err(format!(
            "the token {} (artifact {is_artifact}, zone {:?}), installed {installed:?}",
            live.name, live.zone
        ));
    }
    Ok(if artifact {
        "a receipt-free Llanowar Elves token, an artifact by its installed added Artifact type \
         alone"
            .to_string()
    } else {
        "a receipt-free Llanowar Elves token, not an artifact, nothing installed".to_string()
    })
}

/// Round 10d: the facts of the Saheeli game after Three Steps Ahead copied
/// Mind Stone: Saheeli's one application names Mind Stone as its host and
/// the plain Elves as its model, its values with the added Artifact type;
/// Three Steps Ahead's one target row names Mind Stone; and its copy is a
/// receipt-free artifact Elves token (`r10d_token_facts_v1`). Returns the
/// positions of the application and the target row and a summary, or how
/// they differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r10d_facts_v1(
    game: &GameState,
    [stone, elves, steps, token]: [ObjectId; 4],
) -> Result<(usize, usize, String), String> {
    let history = &game.engine.event_history;
    let json = |at: usize| serde_json::to_value(history.get(at).unwrap()).unwrap();
    let applications: Vec<usize> = (0..history.len())
        .filter(|&at| json(at)["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"].is_object())
        .collect();
    let [application] = applications.as_slice() else {
        return Err(format!("Saheeli applications at {applications:?}"));
    };
    let applied = json(*application)["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"].clone();
    if applied["host"]["object"].as_u64() != Some(u64::from(stone.0))
        || applied["model"]["object"].as_u64() != Some(u64::from(elves.0))
        || applied["values"]["mods"]["added_artifact"].as_bool() != Some(true)
    {
        return Err(format!("Saheeli's application: {applied}"));
    }
    let (_, marks) = r9_cast_marks_v1(game, steps);
    let [(marker, named)] = marks.as_slice() else {
        return Err(format!("Three Steps Ahead's target rows: {marks:?}"));
    };
    if *named != stone {
        return Err(format!("Three Steps Ahead targeted {named:?}"));
    }
    let token_facts = r10d_token_facts_v1(game, token, true)?;
    Ok((
        *application,
        *marker,
        format!(
            "Saheeli's application at {application}, Three Steps Ahead's target row at \
             {marker}, {token_facts}"
        ),
    ))
}

/// Round 10d: the Phyrexian Metamorph's one copy record naming `token`: its
/// row and its copy (as JSON), or why there is none.
#[cfg(feature = "popular-202612-fixtures")]
fn r10d_claim_v1(game: &GameState, token: ObjectId) -> Result<(usize, serde_json::Value), String> {
    let history = &game.engine.event_history;
    let rows: Vec<(usize, serde_json::Value)> = (0..history.len())
        .filter_map(|at| {
            let copy = serde_json::to_value(history.get(at).unwrap()).unwrap()
                ["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]
                .clone();
            (copy["copied"]["source"].as_u64() == Some(u64::from(token.0))).then_some((at, copy))
        })
        .collect();
    let [(row, copy)] = rows.as_slice() else {
        let at: Vec<usize> = rows.iter().map(|(at, _)| *at).collect();
        return Err(format!(
            "the Metamorph's copy records of the token at {at:?}"
        ));
    };
    Ok((*row, copy.clone()))
}

/// Round 10d: `game` with the Phyrexian Metamorph's copy of `token` claiming
/// `values` (JSON, null for none) in its prepared and final records, and
/// its installed modifications made to match; with `token_too`, `token`'s
/// own installed modifications as well. A current value or a later copy's
/// claim alone is no support (rulings 1437-1444).
#[cfg(feature = "popular-202612-fixtures")]
fn r10d_claimed_v1(
    game: &GameState,
    token: ObjectId,
    values: &serde_json::Value,
    token_too: bool,
) -> GameState {
    let (row, copy) = r10d_claim_v1(game, token).expect("the Metamorph's copy record");
    let prepared =
        usize::try_from(copy["prepared_at"].as_u64().expect("the prepared receipt")).unwrap();
    let entrant = serde_json::to_value(game.engine.event_history.get(row).unwrap()).unwrap()
        ["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["entrant"]
        .clone();
    let entrant = crate::state::ObjectLinkV4 {
        object: ObjectId(u32::try_from(entrant["source"].as_u64().unwrap()).unwrap()),
        zone_change_count: u32::try_from(entrant["zone_change_count"].as_u64().unwrap()).unwrap(),
    };
    let mut altered = with_history_row_v1(game, prepared, |prepared_row| {
        prepared_row["MeddlingMageEntryV1"]["journal"]["NoncastCopyPrepared"]["copy"]["values"] =
            values.clone();
    });
    altered = with_history_row_v1(&altered, row, |final_row| {
        final_row["MeddlingMageEntryV1"]["journal"]["MetamorphCopied"]["copy"]["values"] =
            values.clone();
    });
    let installed: Option<crate::eternal_cube_c8b_v1::C8bCopyModsV1> = (!values.is_null())
        .then(|| serde_json::from_value(values["mods"].clone()).unwrap())
        .filter(|mods: &crate::eternal_cube_c8b_v1::C8bCopyModsV1| !mods.is_empty());
    let token_link = live_link_v1(&altered, token);
    let c8b = &mut altered.eternal_v1.as_mut().expect("the eternal state").c8b;
    for (link, edit) in [(entrant, true), (token_link, token_too)] {
        if !edit {
            continue;
        }
        c8b.copy_mods.retain(|(host, _)| *host != link);
        if let Some(mods) = installed.clone() {
            c8b.copy_mods.push((link, mods));
        }
    }
    altered
}

/// Round 10d: `game` after Lightning Bolt from `actor` killed `target`, or
/// why there is none: the engine's halt (a refusal of genuine play) or a
/// setup failure.
#[cfg(feature = "popular-202612-fixtures")]
fn r10d_bolted_v1(
    game: &GameState,
    actor: PlayerId,
    target: ObjectId,
) -> Result<GameState, String> {
    let mut bolted = game.clone();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        r9b_bolted_v1(&mut bolted, actor, target)
    })) {
        Ok(Ok(())) => Ok(bolted),
        Ok(Err(reason)) => Err(reason),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            Err(match bolted.engine.halted {
                Some(halt) => format!("the departure halted ({halt:?}; {first})"),
                None => format!("setup panic, not a halt: {first}"),
            })
        }
    }
}

/// Round 10d: prints a facts line and records it when wrong.
#[cfg(feature = "popular-202612-fixtures")]
fn r10d_fact_v1(wrong: &mut Vec<String>, label: &str, facts: Result<String, String>) {
    let line = match facts {
        Ok(summary) => format!("ok {label}: {summary}"),
        Err(differs) => format!("WRONG {label}: facts differ: {differs}"),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
}

/// Round 10d of PR #1173 (rulings 1437-1444; finding 4 of the review at
/// dfb33c30d). Saheeli, Sublime Artificer's -2 makes `actor`'s Mind Stone a
/// copy of Llanowar Elves, an artifact in addition, which is part of its
/// copiable values (CR 707.9b). Three Steps Ahead in copy mode copies Mind
/// Stone through `eternal_cube_c8b_v1::create_token_copy` with its complete
/// values and no receipt, so the Elves token installs the added Artifact
/// type, and the reanimated Phyrexian Metamorph copying it records that
/// modification. A receipt-free token's modifications beyond a creature
/// grant need a Three Steps Ahead copy whose target had exactly them just
/// before the creation.
///
/// - R10d facts 1: Saheeli's one application (host Mind Stone, model the
///   plain Elves, values with the added Artifact type), Three Steps Ahead's
///   one target row (Mind Stone) and its receipt-free artifact Elves token.
/// - R10d facts 2: the Metamorph's one copy record of the token claims
///   exactly the added Artifact type.
/// - R10d 1 (held): the genuine game.
/// - R10d 2 and 3 (refused): Three Steps Ahead's target row naming the
///   plain Elves (a plain Elves is no evidence of the Artifact type), or
///   replaced by an unrelated row.
/// - R10d 4 (held): that row naming the plain Elves, then restored.
/// - R10d 5 (refused): Saheeli's application record replaced by an
///   unrelated row.
/// - R10d 6 (B21 holds): the genuine game rebuilt.
/// - R10d 7 (held) and 8 (refused): that game after Lightning Bolt killed
///   the token, so only the Metamorph's retained record observes it; then
///   with the target row naming the plain Elves.
/// - R10d facts 3, R10d 9 (held, then refused): Three Steps Ahead copying
///   the plain Elves, a plain token; then the token's installed
///   modifications and the Metamorph's values given the added Artifact type
///   (a current value and a later copy's claim are no support).
/// - R10d 10 (held), 11 (refused) and 12 (held): that game after Lightning
///   Bolt killed the token; the Metamorph's values alone given the added
///   Artifact type; then restored to none.
/// - R10d facts 4, R10d 13 (held): Reflection of Kiki-Jiki copying the
///   Saheeli-modified Mind Stone. Its writer
///   (`standard_cards_v1::try_create_token_copy`, also Blue Sun's
///   Twilight's) copies the definition, face, copied abilities and creature
///   grant only, so its token is a plain Elves, not an artifact.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round10d_popular_three_steps_saheeli_artifact() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let elves_def = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let (mut state, [stone, elves]) = r10d_saheeli_stone_v1(actor);
    let (steps, token) = r9_three_steps_copying_v1(&mut state, actor, stone);
    let facts = r10d_facts_v1(&state, [stone, elves, steps, token]);
    r10d_fact_v1(
        &mut wrong,
        "R10d facts 1",
        facts
            .as_ref()
            .map(|(_, _, summary)| summary.clone())
            .map_err(Clone::clone),
    );
    let evidence = facts
        .ok()
        .map(|(application, marker, _)| (application, marker));
    let finished = reanimated_v1(&state, actor, token);
    r10d_fact_v1(
        &mut wrong,
        "R10d facts 2",
        match &finished {
            Ok(game) => r10d_claim_v1(game, token).and_then(|(row, copy)| {
                let mods = &copy["values"]["mods"];
                (mods["added_artifact"].as_bool() == Some(true)
                    && mods.as_object().is_some_and(|fields| fields.len() == 1))
                .then(|| {
                    format!(
                        "the Metamorph's copy record at {row} claims exactly the added Artifact \
                         type"
                    )
                })
                .ok_or_else(|| format!("the Metamorph's copy record at {row}: {copy}"))
            }),
            Err(reason) => Err(format!("not reached: {reason}")),
        },
    );
    finished_verdicts_v1(
        &mut wrong,
        "R10d 1: the Metamorph copying Three Steps Ahead's copy of Mind Stone, which Saheeli made \
         Llanowar Elves",
        &finished,
        &[],
    );
    let plain_target: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        let link = live_link_v1(game, elves);
        with_history_row_v1(game, at, |row| {
            row["Targeted"]["target"] = link.object.0.into();
            row["Targeted"]["target_zone_change_count"] = link.zone_change_count.into();
        })
    };
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let restored: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, at: usize| {
        let original = serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap();
        with_history_row_v1(&plain_target(game, at), at, |row| *row = original)
    };
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        evidence.map(|(_, marker)| marker),
        &[
            (
                "R10d 2: Three Steps Ahead's target row naming the plain Elves",
                plain_target,
                true,
            ),
            (
                "R10d 3: Three Steps Ahead's target row replaced by an unrelated row",
                unrelated,
                true,
            ),
            (
                "R10d 4: Three Steps Ahead's target row naming the plain Elves, then restored",
                restored,
                false,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        evidence.map(|(application, _)| application),
        &[(
            "R10d 5: Saheeli's application record replaced by an unrelated row",
            unrelated,
            true,
        )],
    );
    finished_relabeled_verdict_v1(
        &mut wrong,
        "R10d 6: the Metamorph copying Three Steps Ahead's copy of Mind Stone",
        actor,
        &finished,
    );
    let departed = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r10d_bolted_v1(game, actor, token));
    finished_verdicts_v1(
        &mut wrong,
        "R10d 7: that game after Lightning Bolt killed the token",
        &departed,
        &[],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        evidence.map(|(_, marker)| marker),
        &[(
            "R10d 8: that departed game, Three Steps Ahead's target row naming the plain Elves",
            plain_target,
            true,
        )],
    );

    // Three Steps Ahead copying the plain Elves: a plain token.
    let mut plain = ready_v1(actor);
    let plain_elves = put(&mut plain, actor, "Llanowar Elves", Zone::Battlefield);
    let (_, plain_token) = r9_three_steps_copying_v1(&mut plain, actor, plain_elves);
    r10d_fact_v1(
        &mut wrong,
        "R10d facts 3",
        r10d_token_facts_v1(&plain, plain_token, false),
    );
    let claimed = serde_json::to_value(crate::copy_entry_v1::CopiableValuesV1 {
        card_def: elves_def,
        face_index: 0,
        mods: crate::eternal_cube_c8b_v1::C8bCopyModsV1 {
            added_artifact: true,
            ..Default::default()
        },
        copied_end_step_sacrifices_v1: 0,
        copied_nightmare_v1: false,
        prototyped: false,
    })
    .unwrap();
    let plain_finished = reanimated_v1(&plain, actor, plain_token);
    let current: &dyn Fn(&GameState) -> GameState =
        &|game: &GameState| r10d_claimed_v1(game, plain_token, &claimed, true);
    finished_verdicts_v1(
        &mut wrong,
        "R10d 9: the Metamorph copying Three Steps Ahead's copy of the plain Elves",
        &plain_finished,
        &[(
            "the token's installed modifications and the Metamorph's values with the added \
             Artifact type",
            current,
        )],
    );
    let plain_departed = plain_finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r10d_bolted_v1(game, actor, plain_token));
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| game.clone();
    let claim: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r10d_claimed_v1(game, plain_token, &claimed, false);
    let unclaimed: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        r10d_claimed_v1(
            &r10d_claimed_v1(game, plain_token, &claimed, false),
            plain_token,
            &serde_json::Value::Null,
            false,
        )
    };
    r9e_edit_verdicts_v1(
        &mut wrong,
        &plain_departed,
        Some(0),
        &[
            (
                "R10d 10: that game after Lightning Bolt killed the plain token",
                unchanged,
                false,
            ),
            (
                "R10d 11: that departed game, the Metamorph's values with the added Artifact type",
                claim,
                true,
            ),
            (
                "R10d 12: that departed game, the Metamorph's values with the added Artifact \
                 type, then restored to none",
                unclaimed,
                false,
            ),
        ],
    );

    // Reflection of Kiki-Jiki copying the Saheeli-modified Mind Stone.
    let (mut reflected, [reflected_stone, _]) = r10d_saheeli_stone_v1(actor);
    let (_, reflection_token, _, _) =
        r9_reflection_copying_v1(&mut reflected, actor, reflected_stone);
    r10d_fact_v1(
        &mut wrong,
        "R10d facts 4",
        r10d_token_facts_v1(&reflected, reflection_token, false),
    );
    finished_verdicts_v1(
        &mut wrong,
        "R10d 13: the Metamorph copying Reflection of Kiki-Jiki's copy of Mind Stone, which \
         Saheeli made Llanowar Elves",
        &reanimated_v1(&reflected, actor, reflection_token),
        &[],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 10h of PR #1173 (rulings 1445-1454): `game` with the `Targeted`
/// row at `at` naming `named`'s live incarnation.
#[cfg(feature = "popular-202612-fixtures")]
fn r10h_retargeted_v1(game: &GameState, at: usize, named: ObjectId) -> GameState {
    let link = live_link_v1(game, named);
    with_history_row_v1(game, at, |row| {
        row["Targeted"]["target"] = link.object.0.into();
        row["Targeted"]["target_zone_change_count"] = link.zone_change_count.into();
    })
}

/// Round 10h: `game` with the `Targeted` row at `at` naming `named`
/// (`r10h_retargeted_v1`), then restored.
#[cfg(feature = "popular-202612-fixtures")]
fn r10h_restored_v1(game: &GameState, at: usize, named: ObjectId) -> GameState {
    let original = serde_json::to_value(game.engine.event_history.get(at).unwrap()).unwrap();
    with_history_row_v1(&r10h_retargeted_v1(game, at, named), at, |row| {
        *row = original;
    })
}

/// Round 10h: the facts of the one entry application whose host is
/// `host`: it names `token` as its donor and records Llanowar Elves with the
/// added Artifact type and the modification `field` (the Illusion's
/// sacrifice, or a creature grant). Returns its position and a summary, or
/// how they differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r10h_entry_facts_v1(
    game: &GameState,
    host: ObjectId,
    token: ObjectId,
    field: &str,
) -> Result<(usize, String), String> {
    let history = &game.engine.event_history;
    let elves = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let rows: Vec<(usize, serde_json::Value)> = (0..history.len())
        .filter_map(|at| {
            let applied = serde_json::to_value(history.get(at).unwrap()).unwrap()
                ["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]
                .clone();
            (applied["host"]["object"].as_u64() == Some(u64::from(host.0))).then_some((at, applied))
        })
        .collect();
    let [(row, applied)] = rows.as_slice() else {
        let at: Vec<usize> = rows.iter().map(|(at, _)| *at).collect();
        return Err(format!("the entry applications of {host:?} at {at:?}"));
    };
    let mods = &applied["values"]["mods"];
    if applied["donor"]["object"].as_u64() != Some(u64::from(token.0))
        || applied["values"]["card_def"].as_u64() != Some(u64::from(elves))
        || mods["added_artifact"].as_bool() != Some(true)
        || matches!(
            mods[field],
            serde_json::Value::Null | serde_json::Value::Bool(false)
        )
    {
        return Err(format!("the entry application at {row}: {applied}"));
    }
    Ok((
        *row,
        format!(
            "the entry application at {row} names the token as its donor and records Llanowar \
             Elves with the added Artifact type and {field}"
        ),
    ))
}

/// Round 10h: the facts of the one Absorbing Man copy record: it names
/// `absorbing` as its host and `token` as its donor and records Llanowar
/// Elves with the added Artifact type, and Absorbing Man is that Elves now.
/// A summary, or how they differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r10h_absorbing_facts_v1(
    game: &GameState,
    absorbing: ObjectId,
    token: ObjectId,
) -> Result<String, String> {
    let history = &game.engine.event_history;
    let elves = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let rows: Vec<(usize, serde_json::Value)> = (0..history.len())
        .filter_map(|at| {
            let applied = serde_json::to_value(history.get(at).unwrap()).unwrap()
                ["CopyEntryProvenanceV1"]["journal"]["AbsorbingCopyApplied"]
                .clone();
            applied.is_object().then_some((at, applied))
        })
        .collect();
    let [(row, applied)] = rows.as_slice() else {
        let at: Vec<usize> = rows.iter().map(|(at, _)| *at).collect();
        return Err(format!("Absorbing Man copy records at {at:?}"));
    };
    if applied["host"]["object"].as_u64() != Some(u64::from(absorbing.0))
        || applied["donor"]["object"].as_u64() != Some(u64::from(token.0))
        || applied["card_def"].as_u64() != Some(u64::from(elves))
        || applied["added_artifact"].as_bool() != Some(true)
        || game.objects.get(absorbing).card_def != elves
        || engine::effective_name(game, absorbing) != "Absorbing Man"
    {
        return Err(format!("the Absorbing Man copy record at {row}: {applied}"));
    }
    Ok(format!(
        "the Absorbing Man copy record at {row} names the token as its donor and records \
         Llanowar Elves with the added Artifact type"
    ))
}

/// Round 10h: plays on from `actor`'s turn. At the opponent's precombat
/// main phase its Absorbing Man becomes a copy of `token`, then play
/// reaches `actor`'s next main phase with that copy still applying. Why
/// not, when it does not.
#[cfg(feature = "popular-202612-fixtures")]
fn r10h_absorbing_turns_v1(
    game: &mut GameState,
    actor: PlayerId,
    absorbing: ObjectId,
    token: ObjectId,
) -> Result<(), String> {
    let opponent = actor.opponent();
    let definition = game.objects.get(token).card_def;
    let turn = game.turn;
    run_until_v1(
        game,
        |state, decision| {
            state.active_player == opponent
                && idle_v1(state, decision)
                && state.objects.get(absorbing).card_def == definition
        },
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(token)) =>
            {
                Some(Action::ChooseTarget(Target::Object(token)))
            }
            _ => None,
        },
    );
    run_until_v1(
        game,
        |state, decision| {
            state.active_player == actor
                && state.turn > turn
                && state.step == Step::Main1
                && idle_v1(state, decision)
        },
        |_, _| None,
    );
    if game.objects.get(absorbing).card_def != definition {
        return Err("setup: Absorbing Man's copy of the token did not last".into());
    }
    Ok(())
}

/// Round 10h: the facts of a chain of Three Steps Ahead copies: each cast
/// in `links` (the spell and its copy) has one target row, naming `source`
/// for the first and the copy before it after that, and each copy is a
/// receipt-free Llanowar Elves token (`r10d_token_facts_v1`), an artifact by
/// its installed added Artifact type alone when `artifact`, else plain.
/// Returns the target rows and a summary, or how they differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r10h_chain_facts_v1(
    game: &GameState,
    source: ObjectId,
    links: &[(ObjectId, ObjectId)],
    artifact: bool,
) -> Result<(Vec<usize>, String), String> {
    let mut markers = Vec::new();
    let mut named = source;
    for (index, &(spell, copy)) in links.iter().enumerate() {
        let (_, marks) = r9_cast_marks_v1(game, spell);
        let [(marker, target)] = marks.as_slice() else {
            return Err(format!("copy {}: target rows {marks:?}", index + 1));
        };
        if *target != named {
            return Err(format!(
                "copy {} targeted {target:?}, not {named:?}",
                index + 1
            ));
        }
        r10d_token_facts_v1(game, copy, artifact)
            .map_err(|differs| format!("copy {}: {differs}", index + 1))?;
        markers.push(*marker);
        named = copy;
    }
    let kind = if artifact {
        "artifacts by their installed added Artifact type alone"
    } else {
        "plain"
    };
    Ok((
        markers,
        format!(
            "{} Three Steps Ahead copies, each of the permanent before, each cast with one target \
             row, all receipt-free Llanowar Elves tokens, {kind}",
            links.len()
        ),
    ))
}

/// Round 10h of PR #1173 (rulings 1445-1454; the selector gap of round
/// 10d). As in round 10d, Saheeli, Sublime Artificer's -2 makes `actor`'s
/// Mind Stone a copy of Llanowar Elves, an artifact in addition, and Three
/// Steps Ahead copies Mind Stone: a receipt-free Elves token with the added
/// Artifact type. Then one permanent alone copies that token: a Phantasmal
/// Image, a Mockingbird or the opponent's Absorbing Man. The reanimated
/// Phyrexian Metamorph copies that permanent, and its check reads the
/// token's modifications as that permanent's record preserves them;
/// Lightning Bolt then kills the token. The token's modifications stand by
/// its supporting Three Steps Ahead copy, checked against what each
/// receiver recorded, never by undoing a receiver's own additions.
///
/// - R10h facts 1: Saheeli's one application, Three Steps Ahead's one
///   target row (Mind Stone) and its receipt-free artifact Elves token.
/// - R10h facts 2, R10h 1 to 6: the Phantasmal Image's one entry
///   application names the token, with the added Artifact type and the
///   Illusion's sacrifice. The Metamorph copying the Image holds (1), and
///   after Lightning Bolt killed the token (2). That departed game is
///   refused with Three Steps Ahead's target row naming the plain Elves
///   (3), holds with that row restored (4), is refused with Saheeli's
///   application record replaced by an unrelated row (5), and holds under
///   B21 (6).
/// - R10h facts 3, R10h 7 to 10: the Mockingbird's one entry application
///   names the token, with the added Artifact type and its Bird grant. The
///   Metamorph copying the Mockingbird holds (7), and after the Bolt (8);
///   refused with the target row naming the plain Elves (9), and holds with
///   it restored (10).
/// - R10h facts 4, R10h 11 to 14: at the opponent's precombat main phase
///   its Absorbing Man becomes a copy of the token, recording the added
///   Artifact type. On `actor`'s next turn the Metamorph copying Absorbing
///   Man holds (11), and after the Bolt (12); refused with the target row
///   naming the plain Elves (13), and holds with it restored (14).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round10h_popular_three_steps_departed_receivers() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, [stone, elves]) = r10d_saheeli_stone_v1(actor);
    let (steps, token) = r9_three_steps_copying_v1(&mut state, actor, stone);
    let facts = r10d_facts_v1(&state, [stone, elves, steps, token]);
    r10d_fact_v1(
        &mut wrong,
        "R10h facts 1",
        facts
            .as_ref()
            .map(|(_, _, summary)| summary.clone())
            .map_err(Clone::clone),
    );
    let evidence = facts
        .ok()
        .map(|(application, marker, _)| (application, marker));
    let marker = evidence.map(|(_, marker)| marker);
    let plain_target: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| r10h_retargeted_v1(game, at, elves);
    let restored: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| r10h_restored_v1(game, at, elves);
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    let departed = |finished: &Result<GameState, String>| {
        finished
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|game| r10d_bolted_v1(game, actor, token))
    };

    // A Phantasmal Image copies the token.
    let mut imaged = state.clone();
    let image = put(&mut imaged, actor, "Phantasmal Image", Zone::Hand);
    add_mana_v1(&mut imaged, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    cast_v1(&mut imaged, image, &[]);
    entry_choosing_v1(&mut imaged, image, token, idle_v1);
    r10d_fact_v1(
        &mut wrong,
        "R10h facts 2",
        r10h_entry_facts_v1(&imaged, image, token, "illusion_sacrifice")
            .map(|(_, summary)| summary),
    );
    let image_finished = reanimated_v1(&imaged, actor, image);
    finished_verdicts_v1(
        &mut wrong,
        "R10h 1: the Metamorph copying the Phantasmal Image of Three Steps Ahead's copy of Mind \
         Stone, which Saheeli made Llanowar Elves",
        &image_finished,
        &[],
    );
    let image_departed = departed(&image_finished);
    finished_verdicts_v1(
        &mut wrong,
        "R10h 2: that game after Lightning Bolt killed the token, which only the Image copied",
        &image_departed,
        &[],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &image_departed,
        marker,
        &[
            (
                "R10h 3: that departed game, Three Steps Ahead's target row naming the plain \
                 Elves",
                plain_target,
                true,
            ),
            (
                "R10h 4: that departed game, the target row naming the plain Elves, then restored",
                restored,
                false,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &image_departed,
        evidence.map(|(application, _)| application),
        &[(
            "R10h 5: that departed game, Saheeli's application record replaced by an unrelated row",
            unrelated,
            true,
        )],
    );
    finished_relabeled_verdict_v1(
        &mut wrong,
        "R10h 6: that departed game, rebuilt",
        actor,
        &image_departed,
    );

    // A Mockingbird copies the token.
    let mut birded = state.clone();
    let bird = r9_mockingbird_copying_v1(&mut birded, actor, token);
    r10d_fact_v1(
        &mut wrong,
        "R10h facts 3",
        r10h_entry_facts_v1(&birded, bird, token, "creature_grant_v1").map(|(_, summary)| summary),
    );
    let bird_finished = reanimated_v1(&birded, actor, bird);
    finished_verdicts_v1(
        &mut wrong,
        "R10h 7: the Metamorph copying the Mockingbird that copied Three Steps Ahead's copy of \
         Mind Stone, which Saheeli made Llanowar Elves",
        &bird_finished,
        &[],
    );
    let bird_departed = departed(&bird_finished);
    finished_verdicts_v1(
        &mut wrong,
        "R10h 8: that game after Lightning Bolt killed the token, which only the Mockingbird \
         copied",
        &bird_departed,
        &[],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &bird_departed,
        marker,
        &[
            (
                "R10h 9: that departed game, Three Steps Ahead's target row naming the plain Elves",
                plain_target,
                true,
            ),
            (
                "R10h 10: that departed game, the target row naming the plain Elves, then restored",
                restored,
                false,
            ),
        ],
    );

    // The opponent's Absorbing Man copies the token.
    let mut absorbing_game = state.clone();
    let absorbing = put(
        &mut absorbing_game,
        actor.opponent(),
        "Absorbing Man",
        Zone::Battlefield,
    );
    let absorbed = continued_v1(&absorbing_game, |game| {
        r10h_absorbing_turns_v1(game, actor, absorbing, token)
    });
    r10d_fact_v1(
        &mut wrong,
        "R10h facts 4",
        absorbed
            .as_ref()
            .map_err(|reason| format!("not reached: {reason}"))
            .and_then(|game| r10h_absorbing_facts_v1(game, absorbing, token)),
    );
    let absorbing_finished = absorbed
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| reanimated_v1(game, actor, absorbing));
    finished_verdicts_v1(
        &mut wrong,
        "R10h 11: on the actor's next turn the Metamorph copying the opponent's Absorbing Man, \
         which copied Three Steps Ahead's copy of Mind Stone, which Saheeli made Llanowar Elves",
        &absorbing_finished,
        &[],
    );
    let absorbing_departed = departed(&absorbing_finished);
    finished_verdicts_v1(
        &mut wrong,
        "R10h 12: that game after Lightning Bolt killed the token, which only Absorbing Man \
         copied",
        &absorbing_departed,
        &[],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &absorbing_departed,
        marker,
        &[
            (
                "R10h 13: that departed game, Three Steps Ahead's target row naming the plain \
                 Elves",
                plain_target,
                true,
            ),
            (
                "R10h 14: that departed game, the target row naming the plain Elves, then restored",
                restored,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 10h of PR #1173 (rulings 1445-1454): a receipt-free intermediate.
/// As in round 10d, Saheeli's -2 makes `actor`'s Mind Stone a copy of
/// Llanowar Elves, an artifact in addition, and Three Steps Ahead copies
/// Mind Stone. A second Three Steps Ahead copies that first token before it
/// departs, so the second token inherits the added Artifact type through
/// the first, which nothing else copies or records. The reanimated
/// Phyrexian Metamorph copies the second token. The first token's
/// modifications are demanded downstream but stand only by its own
/// supporting copy, found by a visited search through strictly earlier
/// receipt-free creations that spends no authentication depth per
/// generation.
///
/// - R10h facts 5, R10h 15 to 20: the two copies, each cast with one target
///   row (Mind Stone, then the first copy), both receipt-free artifact Elves
///   tokens. The Metamorph copying the second copy holds (15), and after
///   Lightning Bolt killed the first copy (16). That departed game is
///   refused with the first or the second Three Steps Ahead's target row
///   naming the plain Elves (17, 18), holds with the first restored (19),
///   and holds under B21 (20).
/// - R10h facts 6, R10h 21 and 22: Three Steps Ahead copying a plain Elves,
///   and a second copying that plain token. After the Bolt killed the first
///   copy the Metamorph copying the second holds (21); with the second
///   token's installed modifications and the Metamorph's values given the
///   added Artifact type, refused (22): a demand downstream of an
///   unobserved intermediate is no support.
/// - R10h facts 7, R10h 23 to 25: ten Three Steps Ahead copies, each of the
///   permanent before, from the Saheeli-modified Mind Stone. The Metamorph
///   copying the tenth holds (23), and after the Bolt killed the first
///   (24); with the first cast's target row naming the plain Elves, refused
///   (25).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round10h_popular_three_steps_unobserved_intermediate() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let elves_def = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let (mut state, [stone, elves]) = r10d_saheeli_stone_v1(actor);
    let first = r9_three_steps_copying_v1(&mut state, actor, stone);
    let second = r9_three_steps_copying_v1(&mut state, actor, first.1);
    let facts = r10h_chain_facts_v1(&state, stone, &[first, second], true);
    r10d_fact_v1(
        &mut wrong,
        "R10h facts 5",
        facts
            .as_ref()
            .map(|(_, summary)| summary.clone())
            .map_err(Clone::clone),
    );
    let markers = facts.ok().map(|(markers, _)| markers);
    let marker = |index: usize| {
        markers
            .as_ref()
            .and_then(|markers| markers.get(index).copied())
    };
    let plain_target: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| r10h_retargeted_v1(game, at, elves);
    let restored: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| r10h_restored_v1(game, at, elves);
    let finished = reanimated_v1(&state, actor, second.1);
    finished_verdicts_v1(
        &mut wrong,
        "R10h 15: the Metamorph copying the second Three Steps Ahead copy, of the first, of Mind \
         Stone, which Saheeli made Llanowar Elves",
        &finished,
        &[],
    );
    let departed = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r10d_bolted_v1(game, actor, first.1));
    finished_verdicts_v1(
        &mut wrong,
        "R10h 16: that game after Lightning Bolt killed the first copy, which nothing else copied",
        &departed,
        &[],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        marker(0),
        &[(
            "R10h 17: that departed game, the first Three Steps Ahead's target row naming the \
             plain Elves",
            plain_target,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        marker(1),
        &[(
            "R10h 18: that departed game, the second Three Steps Ahead's target row naming the \
             plain Elves",
            plain_target,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        marker(0),
        &[(
            "R10h 19: that departed game, the first target row naming the plain Elves, then \
             restored",
            restored,
            false,
        )],
    );
    finished_relabeled_verdict_v1(
        &mut wrong,
        "R10h 20: that departed game, rebuilt",
        actor,
        &departed,
    );

    // A plain chain: Three Steps Ahead copying a plain Elves, then its copy.
    let mut plain = ready_v1(actor);
    let plain_elves = put(&mut plain, actor, "Llanowar Elves", Zone::Battlefield);
    let plain_first = r9_three_steps_copying_v1(&mut plain, actor, plain_elves);
    let plain_second = r9_three_steps_copying_v1(&mut plain, actor, plain_first.1);
    r10d_fact_v1(
        &mut wrong,
        "R10h facts 6",
        r10h_chain_facts_v1(&plain, plain_elves, &[plain_first, plain_second], false)
            .map(|(_, summary)| summary),
    );
    let claimed = serde_json::to_value(crate::copy_entry_v1::CopiableValuesV1 {
        card_def: elves_def,
        face_index: 0,
        mods: crate::eternal_cube_c8b_v1::C8bCopyModsV1 {
            added_artifact: true,
            ..Default::default()
        },
        copied_end_step_sacrifices_v1: 0,
        copied_nightmare_v1: false,
        prototyped: false,
    })
    .unwrap();
    let plain_departed = reanimated_v1(&plain, actor, plain_second.1)
        .and_then(|game| r10d_bolted_v1(&game, actor, plain_first.1));
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| game.clone();
    let claim: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r10d_claimed_v1(game, plain_second.1, &claimed, true);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &plain_departed,
        Some(0),
        &[
            (
                "R10h 21: the Metamorph copying the second copy of a plain chain, after Lightning \
                 Bolt killed the first copy",
                unchanged,
                false,
            ),
            (
                "R10h 22: that departed game, the second token's installed modifications and the \
                 Metamorph's values with the added Artifact type",
                claim,
                true,
            ),
        ],
    );

    // Ten generations of Three Steps Ahead copies.
    let (mut long, [long_stone, long_elves]) = r10d_saheeli_stone_v1(actor);
    let mut links = Vec::new();
    let mut source = long_stone;
    for _ in 0..10 {
        let link = r9_three_steps_copying_v1(&mut long, actor, source);
        source = link.1;
        links.push(link);
    }
    let long_facts = r10h_chain_facts_v1(&long, long_stone, &links, true);
    r10d_fact_v1(
        &mut wrong,
        "R10h facts 7",
        long_facts
            .as_ref()
            .map(|(_, summary)| summary.clone())
            .map_err(Clone::clone),
    );
    let long_marker = long_facts
        .ok()
        .and_then(|(markers, _)| markers.first().copied());
    let long_finished = reanimated_v1(&long, actor, source);
    finished_verdicts_v1(
        &mut wrong,
        "R10h 23: the Metamorph copying the tenth of ten Three Steps Ahead copies, each of the \
         permanent before, from Mind Stone, which Saheeli made Llanowar Elves",
        &long_finished,
        &[],
    );
    let long_departed = long_finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r10d_bolted_v1(game, actor, links[0].1));
    finished_verdicts_v1(
        &mut wrong,
        "R10h 24: that game after Lightning Bolt killed the first copy",
        &long_departed,
        &[],
    );
    let long_plain_target: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| r10h_retargeted_v1(game, at, long_elves);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &long_finished,
        long_marker,
        &[(
            "R10h 25: the Metamorph copying the tenth copy, the first cast's target row naming the \
             plain Elves",
            long_plain_target,
            true,
        )],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 11a: the facts of a receipt-free copy `token` of a Mockingbird
/// `model` that entered as Llanowar Elves: a Bird with flying, an artifact
/// by the added Artifact type exactly when `artifact`, no receipt naming
/// it, and its installed modifications, with a creature grant, the
/// Mockingbird's. A summary, or how they differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r11a_token_facts_v1(
    game: &GameState,
    token: ObjectId,
    model: ObjectId,
    artifact: bool,
) -> Result<String, String> {
    let live = game.objects.get(token);
    let installed = crate::eternal_cube_c8b_v1::current_copy_mods(game, live_link_v1(game, token))
        .unwrap_or_default();
    let modeled = crate::eternal_cube_c8b_v1::current_copy_mods(game, live_link_v1(game, model))
        .unwrap_or_default();
    let is_artifact = engine::object_has_type(game, token, crate::card_def::CardType::Artifact);
    if crate::card_def::card_id_by_name("Llanowar Elves") != Some(live.card_def)
        || !live.v4.is_token
        || live.zone != Zone::Battlefield
        || is_artifact != artifact
        || installed.added_artifact != artifact
        || installed.creature_grant_v1 == Default::default()
        || installed != modeled
        || !bird_granted_v1(game, token)
        || token_receipts_v1(game)
            .iter()
            .any(|&(_, named, _)| named == token)
    {
        return Err(format!(
            "the token {} (artifact {is_artifact}, zone {:?}), installed {installed:?}, the \
             Mockingbird's {modeled:?}",
            live.name, live.zone
        ));
    }
    Ok(format!(
        "a receipt-free Llanowar Elves token, a Bird with flying{}, its installed modifications \
         the copied Mockingbird's",
        if artifact {
            " and an artifact"
        } else {
            ", not an artifact"
        }
    ))
}

/// Round 11a: the facts of the Saheeli game after a Mockingbird copied Mind
/// Stone and Three Steps Ahead copied that Mockingbird: Saheeli's one
/// application names Mind Stone as its host and the plain Elves as its
/// model, its values with the added Artifact type; the first Mockingbird's
/// one entry application names Mind Stone as its donor and records
/// Llanowar Elves with the added Artifact type and its grant
/// (`r10h_entry_facts_v1`); Three Steps Ahead's one target row names the
/// first Mockingbird; and its copy is a receipt-free artifact Bird
/// (`r11a_token_facts_v1`). Returns the positions of the application, the
/// entry application and the target row, and a summary, or how they
/// differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r11a_facts_v1(
    game: &GameState,
    [stone, elves, first_bird, steps, token]: [ObjectId; 5],
) -> Result<([usize; 3], String), String> {
    let history = &game.engine.event_history;
    let json = |at: usize| serde_json::to_value(history.get(at).unwrap()).unwrap();
    let applications: Vec<usize> = (0..history.len())
        .filter(|&at| json(at)["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"].is_object())
        .collect();
    let [application] = applications.as_slice() else {
        return Err(format!("Saheeli applications at {applications:?}"));
    };
    let applied = json(*application)["CopyEntryProvenanceV1"]["journal"]["SaheeliApplied"].clone();
    if applied["host"]["object"].as_u64() != Some(u64::from(stone.0))
        || applied["model"]["object"].as_u64() != Some(u64::from(elves.0))
        || applied["values"]["mods"]["added_artifact"].as_bool() != Some(true)
    {
        return Err(format!("Saheeli's application: {applied}"));
    }
    let (entry, _) = r10h_entry_facts_v1(game, first_bird, stone, "creature_grant_v1")?;
    let (_, marks) = r9_cast_marks_v1(game, steps);
    let [(marker, named)] = marks.as_slice() else {
        return Err(format!("Three Steps Ahead's target rows: {marks:?}"));
    };
    if *named != first_bird {
        return Err(format!("Three Steps Ahead targeted {named:?}"));
    }
    let token_facts = r11a_token_facts_v1(game, token, first_bird, true)?;
    Ok((
        [*application, entry, *marker],
        format!(
            "Saheeli's application at {application}; the first Mockingbird's entry application \
             at {entry} names Mind Stone as its donor and records Llanowar Elves with the added \
             Artifact type and its grant; Three Steps Ahead's target row at {marker} names the \
             first Mockingbird; {token_facts}"
        ),
    ))
}

/// Round 11a: the facts of the plain game: Three Steps Ahead's copy
/// `token` of the Mockingbird `first`, which entered as a plain Llanowar
/// Elves, is a receipt-free Bird that is not an artifact
/// (`r11a_token_facts_v1`), and the one entry application of the
/// Mockingbird `second` names it as its donor and records Llanowar Elves
/// with its grant and no added Artifact type. A summary, or how they
/// differ.
#[cfg(feature = "popular-202612-fixtures")]
fn r11a_plain_facts_v1(
    game: &GameState,
    [first, token, second]: [ObjectId; 3],
) -> Result<String, String> {
    let token_facts = r11a_token_facts_v1(game, token, first, false)?;
    let history = &game.engine.event_history;
    let elves = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
    let rows: Vec<(usize, serde_json::Value)> = (0..history.len())
        .filter_map(|at| {
            let applied = serde_json::to_value(history.get(at).unwrap()).unwrap()
                ["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]
                .clone();
            (applied["host"]["object"].as_u64() == Some(u64::from(second.0)))
                .then_some((at, applied))
        })
        .collect();
    let [(row, applied)] = rows.as_slice() else {
        let at: Vec<usize> = rows.iter().map(|(at, _)| *at).collect();
        return Err(format!("the entry applications of {second:?} at {at:?}"));
    };
    let mods = &applied["values"]["mods"];
    if applied["donor"]["object"].as_u64() != Some(u64::from(token.0))
        || applied["values"]["card_def"].as_u64() != Some(u64::from(elves))
        || mods["added_artifact"].as_bool() == Some(true)
        || matches!(
            mods["creature_grant_v1"],
            serde_json::Value::Null | serde_json::Value::Bool(false)
        )
    {
        return Err(format!("the entry application at {row}: {applied}"));
    }
    Ok(format!(
        "{token_facts}; the second Mockingbird's entry application at {row} names the token as \
         its donor and records Llanowar Elves with its grant and no added Artifact type"
    ))
}

/// Round 11a: `game` with the Mockingbird `bird`'s entry application, its
/// installed modifications, and the Phyrexian Metamorph's copy of it (its
/// prepared and final records and its installed modifications,
/// `r10d_claimed_v1`) given `added_artifact` = `artifact`. Without a
/// Metamorph copy record with values, only the Mockingbird's own are
/// changed.
#[cfg(feature = "popular-202612-fixtures")]
fn r11a_demanded_v1(game: &GameState, bird: ObjectId, artifact: bool) -> GameState {
    let history = &game.engine.event_history;
    let entry = (0..history.len()).find(|&at| {
        serde_json::to_value(history.get(at).unwrap()).unwrap()["CopyEntryProvenanceV1"]["journal"]
            ["EntryCopyApplied"]["host"]["object"]
            .as_u64()
            == Some(u64::from(bird.0))
    });
    let mut altered = match entry {
        Some(at) => with_history_row_v1(game, at, |row| {
            row["CopyEntryProvenanceV1"]["journal"]["EntryCopyApplied"]["values"]["mods"]
                ["added_artifact"] = artifact.into();
        }),
        None => game.clone(),
    };
    match r10d_claim_v1(&altered, bird) {
        Ok((_, copy)) if !copy["values"].is_null() => {
            let mut values = copy["values"].clone();
            values["mods"]["added_artifact"] = artifact.into();
            r10d_claimed_v1(&altered, bird, &values, true)
        }
        _ => {
            let link = live_link_v1(&altered, bird);
            let c8b = &mut altered.eternal_v1.as_mut().expect("the eternal state").c8b;
            if let Some(entry) = c8b.copy_mods.iter_mut().find(|(host, _)| *host == link) {
                entry.1.added_artifact = artifact;
            }
            altered
        }
    }
}

/// Round 11a of PR #1173 (rulings 1455-1462; finding 4 of the review at
/// dec9bec72): a receipt-free token whose grant nothing observes. As in
/// round 10d, Saheeli's -2 makes `actor`'s Mind Stone a copy of Llanowar
/// Elves, an artifact in addition. A Mockingbird copies Mind Stone, a Bird
/// with flying and the added Artifact type, and Three Steps Ahead copies
/// that Mockingbird: a receipt-free artifact Elves token with the Bird
/// grant. A second Mockingbird copies the token. It preserves the Artifact
/// type and applies its own grant, which replaces the token's, so its
/// record observes nothing of the token's grant. The reanimated Phyrexian
/// Metamorph copies the second Mockingbird. After Lightning Bolt kills the
/// token its grant is unobserved, which is no empty grant: the first
/// Mockingbird, which Three Steps Ahead copied just before the creation,
/// is an independently supported earlier source whose values the second
/// Mockingbird's record admits.
///
/// - R11a facts 1: Saheeli's one application (host Mind Stone, model the
///   plain Elves, the added Artifact type), the first Mockingbird's one
///   entry application (donor Mind Stone; Llanowar Elves, the added
///   Artifact type and its grant), Three Steps Ahead's one target row (the
///   first Mockingbird) and its receipt-free token, an artifact Bird with
///   flying whose installed modifications are the first Mockingbird's.
/// - R11a facts 2: the second Mockingbird's one entry application names
///   the token and records Llanowar Elves, the added Artifact type and its
///   grant.
/// - R11a 1 (held): the Metamorph copying the second Mockingbird, the
///   token live.
/// - R11a 2 (held): that game after Lightning Bolt killed the token.
/// - R11a 3 (refused) and 4 (held): that departed game with Three Steps
///   Ahead's target row naming the plain Elves, then restored.
/// - R11a 5 to 7 (refused): that departed game with Three Steps Ahead's
///   target row, the first Mockingbird's entry application or Saheeli's
///   application replaced by an unrelated row: no supported earlier
///   source.
/// - R11a 8 (B21 holds): that departed game rebuilt.
/// - R11a facts 3, R11a 9 to 11: the same sequence from a plain Llanowar
///   Elves, a plain Bird token. After the Bolt the Metamorph copying the
///   second Mockingbird holds (9). With the second Mockingbird's entry
///   application, its installed modifications and the Metamorph's values
///   given the added Artifact type, refused (10): a later demand with no
///   earlier source of the type is no support. Restored, held (11).
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn flat_v9_round11a_popular_two_mockingbirds_departed_three_steps_donor() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, [stone, elves]) = r10d_saheeli_stone_v1(actor);
    let first_bird = r9_mockingbird_copying_v1(&mut state, actor, stone);
    let (steps, token) = r9_three_steps_copying_v1(&mut state, actor, first_bird);
    let facts = r11a_facts_v1(&state, [stone, elves, first_bird, steps, token]);
    r10d_fact_v1(
        &mut wrong,
        "R11a facts 1",
        facts
            .as_ref()
            .map(|(_, summary)| summary.clone())
            .map_err(Clone::clone),
    );
    let rows = facts.ok().map(|(rows, _)| rows);
    let second_bird = r9_mockingbird_copying_v1(&mut state, actor, token);
    r10d_fact_v1(
        &mut wrong,
        "R11a facts 2",
        r10h_entry_facts_v1(&state, second_bird, token, "creature_grant_v1")
            .map(|(_, summary)| summary),
    );
    let finished = reanimated_v1(&state, actor, second_bird);
    finished_verdicts_v1(
        &mut wrong,
        "R11a 1: the Metamorph copying the second Mockingbird, which copied Three Steps Ahead's \
         copy of the first Mockingbird, which copied Mind Stone, which Saheeli made Llanowar \
         Elves",
        &finished,
        &[],
    );
    let departed = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r10d_bolted_v1(game, actor, token));
    finished_verdicts_v1(
        &mut wrong,
        "R11a 2: that game after Lightning Bolt killed the token, which only the second \
         Mockingbird copied",
        &departed,
        &[],
    );
    let plain_target: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| r10h_retargeted_v1(game, at, elves);
    let restored: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, at: usize| r10h_restored_v1(game, at, elves);
    let unrelated: &dyn Fn(&GameState, usize) -> GameState = &r9_unrelated_row_v1;
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        rows.map(|[_, _, marker]| marker),
        &[
            (
                "R11a 3: that departed game, Three Steps Ahead's target row naming the plain \
                 Elves",
                plain_target,
                true,
            ),
            (
                "R11a 4: that departed game, the target row naming the plain Elves, then restored",
                restored,
                false,
            ),
            (
                "R11a 5: that departed game, Three Steps Ahead's target row replaced by an \
                 unrelated row",
                unrelated,
                true,
            ),
        ],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        rows.map(|[_, entry, _]| entry),
        &[(
            "R11a 6: that departed game, the first Mockingbird's entry application replaced by \
             an unrelated row",
            unrelated,
            true,
        )],
    );
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        rows.map(|[application, _, _]| application),
        &[(
            "R11a 7: that departed game, Saheeli's application record replaced by an unrelated \
             row",
            unrelated,
            true,
        )],
    );
    finished_relabeled_verdict_v1(
        &mut wrong,
        "R11a 8: that departed game, rebuilt",
        actor,
        &departed,
    );

    // The same sequence from a plain Llanowar Elves.
    let mut plain = ready_v1(actor);
    let plain_elves = put(&mut plain, actor, "Llanowar Elves", Zone::Battlefield);
    let plain_first = r9_mockingbird_copying_v1(&mut plain, actor, plain_elves);
    let (_, plain_token) = r9_three_steps_copying_v1(&mut plain, actor, plain_first);
    let plain_second = r9_mockingbird_copying_v1(&mut plain, actor, plain_token);
    r10d_fact_v1(
        &mut wrong,
        "R11a facts 3",
        r11a_plain_facts_v1(&plain, [plain_first, plain_token, plain_second]),
    );
    let plain_departed = reanimated_v1(&plain, actor, plain_second)
        .and_then(|game| r10d_bolted_v1(&game, actor, plain_token));
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| game.clone();
    let demanded: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r11a_demanded_v1(game, plain_second, true);
    let undemanded: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        r11a_demanded_v1(
            &r11a_demanded_v1(game, plain_second, true),
            plain_second,
            false,
        )
    };
    r9e_edit_verdicts_v1(
        &mut wrong,
        &plain_departed,
        Some(0),
        &[
            (
                "R11a 9: the plain game, the Metamorph copying the second Mockingbird after \
                 Lightning Bolt killed the token",
                unchanged,
                false,
            ),
            (
                "R11a 10: that departed game, the second Mockingbird's entry application, its \
                 installed modifications and the Metamorph's values with the added Artifact type",
                demanded,
                true,
            ),
            (
                "R11a 11: that departed game, those values with the added Artifact type, then \
                 restored",
                undemanded,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 11a of PR #1173 (rulings 1455-1462): prints a facts line and
/// records it when wrong (`r10d_fact_v1`, outside the Popular fixtures).
fn r11a_fact_v1(wrong: &mut Vec<String>, label: &str, facts: Result<String, String>) {
    let line = match facts {
        Ok(summary) => format!("ok {label}: {summary}"),
        Err(differs) => format!("WRONG {label}: facts differ: {differs}"),
    };
    println!("{line}");
    if line.starts_with("WRONG") {
        wrong.push(line);
    }
}

/// Round 11a: `game` after Lightning Bolt from `actor` killed `target`, or
/// why there is none: the engine's halt (a refusal of genuine play) or a
/// setup failure (`r10d_bolted_v1`, outside the Popular fixtures).
fn r11a_bolted_v1(
    game: &GameState,
    actor: PlayerId,
    target: ObjectId,
) -> Result<GameState, String> {
    let mut bolted = game.clone();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bolt = put(&mut bolted, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(&mut bolted, actor, &[(ManaColor::R, 1)]);
        cast_v1(&mut bolted, bolt, &[Target::Object(target)]);
        settle_choosing_v1(&mut bolted, None);
    })) {
        Ok(()) if bolted.objects.get(target).zone == Zone::Battlefield => {
            Err("setup: the Bolt's target survived".into())
        }
        Ok(()) => Ok(bolted),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            Err(match bolted.engine.halted {
                Some(halt) => format!("the departure halted ({halt:?}; {first})"),
                None => format!("setup panic, not a halt: {first}"),
            })
        }
    }
}

/// Round 11a: the facts of the paid game: `token`'s receipt names `donor`
/// as its donor and records no modifications, and `token` (generation 0)
/// and `donor` are on the battlefield face up, not artifacts, with nothing
/// installed. A summary, or how they differ.
fn r11a_paid_facts_v1(
    game: &GameState,
    token: ObjectId,
    donor: ObjectId,
) -> Result<String, String> {
    let receipt = token_receipt_json_v1(game, token);
    let mods = &receipt["values"]["mods"];
    let none_recorded = mods.is_null() || mods.as_object().is_some_and(|map| map.is_empty());
    let unmodified = |object: ObjectId| {
        let live = game.objects.get(object);
        live.zone == Zone::Battlefield
            && live.v4.face_down_v1.is_none()
            && !engine::object_has_type(game, object, crate::card_def::CardType::Artifact)
            && crate::eternal_cube_c8b_v1::current_copy_mods(game, live_link_v1(game, object))
                .unwrap_or_default()
                .is_empty()
    };
    if receipt["donor"]["object"].as_u64() != Some(u64::from(donor.0))
        || !none_recorded
        || game.objects.get(token).zone_change_count != 0
        || !unmodified(token)
        || !unmodified(donor)
    {
        return Err(format!("the second paid copy's receipt: {receipt}"));
    }
    Ok(
        "the second receipt names the Insect as its donor and records no modifications; its \
         token and the Insect are on the battlefield face up, not artifacts, with nothing \
         installed"
            .to_string(),
    )
}

/// Round 11a of PR #1173 (rulings 1455-1462; finding 5 of the review at
/// dec9bec72): an unselected paid receipt's modifications, in Eternal
/// without Popular. As in round 10, two landfalls on later turns each make
/// one paid copy of the fallback Green Insect that Springheart Nantuko is
/// bestowed on, each a singleton batch with its own receipt, and the
/// reanimated Phyrexian Metamorph copies the first. The writer
/// (`eternal_cube_c8b_v1::create_token_copy`) records the values it reads
/// from each new token (`capture_battlefield_copiable_values`), which a
/// paid copy takes from the creature it copies. Only the first receipt is
/// compared with its donor's authenticated values. The second is read by
/// the checks every Springheart receipt faces, which compare its
/// modifications with nothing but itself.
///
/// - R11a facts 4: the second receipt names the Insect as its donor and
///   records no modifications; its token and the Insect are live, face up
///   and not artifacts, with nothing installed.
/// - R11a 12 (held): the genuine game.
/// - R11a 13 (refused) and 14 (held): the second receipt's values with the
///   added Artifact type, which its live token, never rewritten, does not
///   have; then restored.
/// - R11a 15 (held): that game after Lightning Bolt killed the second paid
///   copy, whose installed modifications are then gone.
/// - R11a 16 (refused) and 17 (held): that departed game with the second
///   receipt's values given the added Artifact type, which the Insect it
///   copied, live and never rewritten, does not have; then restored.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round11a_eternal_unselected_paid_modifications() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (mut state, insects, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, first, _), (_, second, _)] = receipts.as_slice() else {
        panic!("expected two paid copies, got {receipts:?}");
    };
    let (first, second) = (*first, *second);
    let finished = reanimated_v1(&state, actor, first);
    r11a_fact_v1(
        &mut wrong,
        "R11a facts 4",
        finished
            .as_ref()
            .map_err(|reason| format!("not reached: {reason}"))
            .and_then(|game| r11a_paid_facts_v1(game, second, insects[0])),
    );
    let original = token_receipt_json_v1(&state, second)["values"].clone();
    let mut artifact_values = original.clone();
    artifact_values["mods"]["added_artifact"] = true.into();
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| game.clone();
    let artifact: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        with_token_record_field_v1(game, second, "values", artifact_values.clone())
    };
    let restored: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        with_token_record_field_v1(
            &with_token_record_field_v1(game, second, "values", artifact_values.clone()),
            second,
            "values",
            original.clone(),
        )
    };
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        Some(0),
        &[
            (
                "R11a 12: the Metamorph copying the first paid copy, the second unselected and \
                 live",
                unchanged,
                false,
            ),
            (
                "R11a 13: that game, the second receipt's values with the added Artifact type",
                artifact,
                true,
            ),
            (
                "R11a 14: that game, the second receipt's values with the added Artifact type, \
                 then restored",
                restored,
                false,
            ),
        ],
    );
    let departed = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r11a_bolted_v1(game, actor, second));
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        Some(0),
        &[
            (
                "R11a 15: that game after Lightning Bolt killed the second paid copy",
                unchanged,
                false,
            ),
            (
                "R11a 16: that departed game, the second receipt's values with the added \
                 Artifact type",
                artifact,
                true,
            ),
            (
                "R11a 17: that departed game, the second receipt's values with the added \
                 Artifact type, then restored",
                restored,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 11e: an unrelated token of the response's controller later in
/// that step cannot credit a stifled response with the departed Arbor's
/// return. After Animate Dead returns the Arbor under its caster, the
/// actor cracks Polluted Delta in that same main phase, and the fetched
/// Island's landfall makes a Green Insect. Lightning Bolt kills the Arbor
/// on the actor's turn and the Aura falls after it. A real Guide return
/// loses the waiting Aura at once, before its landfall copy, and one made
/// while Animate Dead enchants the Angler leaves the Aura on the Angler
/// its own trigger returns.
#[test]
fn flat_v9_round11e_eternal_delta_insect_after_departed_arbor() {
    r11e_delta_arbor_return_v1(
        "Flash",
        &[
            (
                "R11e: Guide stifled before departed Arbor, Delta Insect",
                true,
                false,
            ),
            (
                "R11e: Guide returned departed Arbor, Delta Insect",
                false,
                false,
            ),
            (
                "R11e: Guide returned departed Arbor while Animate Dead returned Angler, \
                 Delta Insect",
                false,
                true,
            ),
        ],
    );
    r11e_delta_arbor_return_v1(
        "Necromancy",
        &[(
            "R11e: Necromancy stifled before departed Arbor, Delta Insect",
            true,
            false,
        )],
    );
}

#[test]
fn flat_v9_round12_eternal_reanimated_angler_after_animated_arbor() {
    delta_arbor_return_v1(
        "Flash",
        &[("Guide stifled, later Reanimate and Delta", true, false)],
        DeltaSpellV1::ReanimateAngler,
    );
}

#[test]
fn flat_v9_round12_eternal_reanimated_angler_after_stifled_necromancy() {
    delta_arbor_return_v1(
        "Necromancy",
        &[("Necromancy stifled, later Reanimate and Delta", true, false)],
        DeltaSpellV1::ReanimateAngler,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeltaSpellV1 {
    None,
    ReanimateAngler,
    ReanimateArbor,
    Exhume,
    Ritual,
    /// Round 13a (rulings 1529-1538): Dark Ritual above the waiting
    /// trigger, then the Angler leaves after the step, so its pair is
    /// pruned before the restore.
    RitualPruned,
    /// Round 13a: Emeritus of Ideation's prepared Ancestral Recall, cast
    /// from exile above the waiting trigger in place of Dark Ritual, then
    /// the same departure.
    PreparedPruned,
    /// Round 13a: that Recall cast above the waiting trigger after Stifle
    /// resolves, before Animate Dead returns the Arbor.
    PreparedResponse,
    /// Round 13a: the caster's Recurring Nightmare later in that main phase
    /// returns the caster's own creature card.
    LaterNightmare,
    /// Round 13a: the caster's Karmic Guide, cast later in that main phase,
    /// returns that card instead.
    LaterGuide,
    /// A second Guide enters through Flash while the Aura still waits.
    SuppressedGuide,
}

impl DeltaSpellV1 {
    /// A spell cast above Animate Dead's trigger after the Arbor's return.
    fn waits(self) -> bool {
        matches!(
            self,
            Self::Ritual | Self::RitualPruned | Self::PreparedPruned | Self::SuppressedGuide
        )
    }

    /// The Angler leaves after the step.
    fn prunes(self) -> bool {
        matches!(
            self,
            Self::RitualPruned | Self::PreparedPruned | Self::SuppressedGuide
        )
    }

    /// Emeritus of Ideation enters prepared for the caster first.
    fn prepares(self) -> bool {
        matches!(self, Self::PreparedPruned | Self::PreparedResponse)
    }

    /// The caster's own creature card returns later in that main phase.
    fn returns_own(self) -> bool {
        matches!(self, Self::LaterNightmare | Self::LaterGuide)
    }
}

#[test]
fn flat_v9_round12_eternal_zero_value_return_after_animated_arbor() {
    delta_arbor_return_v1(
        "Flash",
        &[(
            "Guide stifled, later zero-value Reanimate and Delta",
            true,
            false,
        )],
        DeltaSpellV1::ReanimateArbor,
    );
}

#[test]
fn flat_v9_round12_eternal_exhume_after_animated_arbor() {
    delta_arbor_return_v1(
        "Flash",
        &[("Guide stifled, later Exhume and Delta", true, false)],
        DeltaSpellV1::Exhume,
    );
}

#[test]
fn flat_v9_round12_eternal_ritual_before_animated_angler() {
    delta_arbor_return_v1(
        "Flash",
        &[(
            "Guide returned Arbor, Ritual before Animate Dead returned Angler",
            false,
            true,
        )],
        DeltaSpellV1::Ritual,
    );
}

/// Round 13a of PR #1173 (rulings 1529-1538): the Ritual game with the
/// Angler gone after the step, so the pruned pair no longer decides the
/// Arbor's return and the waiting Aura's evidence must.
#[test]
fn flat_v9_round13_eternal_ritual_before_pruned_angler() {
    delta_arbor_return_v1(
        "Flash",
        &[(
            "Guide returned Arbor, Ritual before Animate Dead returned Angler, pair pruned",
            false,
            true,
        )],
        DeltaSpellV1::RitualPruned,
    );
}

/// Round 13a: a prepared Ancestral Recall in place of Dark Ritual. It
/// leaves the stack by its own cast identity (`PrepareCopyCeasedV1`), with
/// no move of its card.
#[test]
fn flat_v9_round13_eternal_prepared_recall_before_pruned_angler() {
    delta_arbor_return_v1(
        "Flash",
        &[(
            "Guide returned Arbor, prepared Recall before Animate Dead returned Angler, pair pruned",
            false,
            true,
        )],
        DeltaSpellV1::PreparedPruned,
    );
}

/// Round 13a: the same Recall as a completed response before Animate Dead
/// returns the Arbor in the stifled game.
#[test]
fn flat_v9_round13_eternal_prepared_recall_before_animated_arbor() {
    delta_arbor_return_v1(
        "Flash",
        &[(
            "Guide stifled, prepared Recall before Animate Dead returned Arbor, Delta",
            true,
            false,
        )],
        DeltaSpellV1::PreparedResponse,
    );
}

/// Round 13a: in the stifled game the caster's Recurring Nightmare later
/// returns the caster's own creature card. Its published target binds that
/// return, so it is not Animate Dead's.
#[test]
fn flat_v9_round13_eternal_later_nightmare_after_animated_arbor() {
    delta_arbor_return_v1(
        "Flash",
        &[("Guide stifled, later Nightmare and Delta", true, false)],
        DeltaSpellV1::LaterNightmare,
    );
}

/// A Guide cast from hand after the entry needs an empty stack here.
/// The waiting trigger had finished before this cast, whatever the Guide targeted.
#[test]
fn flat_v9_round13_eternal_later_guide_after_animated_arbor() {
    delta_arbor_return_v1(
        "Flash",
        &[("Guide stifled, later Guide and Delta", true, false)],
        DeltaSpellV1::LaterGuide,
    );
}

/// With the Aura still waiting, Flash can instead put a Guide onto the
/// battlefield. Thrull stops its trigger, then the Aura brings back Angler.
#[test]
fn flat_v9_round13_eternal_suppressed_guide_before_pruned_angler() {
    delta_arbor_return_v1(
        "Flash",
        &[(
            "Guide returned Arbor, second Guide suppressed before Animate Dead returned Angler",
            false,
            true,
        )],
        DeltaSpellV1::SuppressedGuide,
    );
}

/// The R11 departed-Arbor game for each case (its label, whether Stifle
/// counters the response's trigger, and whether Animate Dead enchants the
/// Angler rather than the Arbor), with the actor's Polluted Delta cracked
/// for an Insect in the caster's main phase after the Arbor's return.
fn r11e_delta_arbor_return_v1(response: &str, cases: &[(&str, bool, bool)]) {
    delta_arbor_return_v1(response, cases, DeltaSpellV1::None);
}

fn delta_arbor_return_v1(response: &str, cases: &[(&str, bool, bool)], later: DeltaSpellV1) {
    let actor = PlayerId::P0;
    let caster = actor.opponent();
    let main = |game: &GameState, decision: &Decision, player: PlayerId| {
        game.active_player == player
            && game.step == Step::Main1
            && idle_v1(game, decision)
            && matches!(decision, Decision::CastSpellOrPass { player: priority, .. } if *priority == player)
    };
    let moves =
        |game: &GameState, id: ObjectId| r9e_moves_v1(game, id, 0..game.engine.event_history.len());
    let link = |game: &GameState, object: ObjectId| crate::state::ObjectLinkV4 {
        object,
        zone_change_count: game.objects.get(object).zone_change_count,
    };
    let insect_def =
        crate::card_def::card_id_by_name(crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN).unwrap();
    // A prepared copy's departure: the `PrepareCopyCeasedV1` row naming its
    // own cast's identity, with no move of its card off the stack.
    let ceased = |game: &GameState, copy: ObjectId| {
        let history = &game.engine.event_history;
        let cast = history
            .iter()
            .find_map(|row| match row {
                CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == copy => {
                    Some(receipt.stack_item_id)
                }
                _ => None,
            })
            .expect("the prepared copy's cast receipt");
        assert!(!history.iter().any(|row| matches!(
            row,
            CommittedEvent::ZoneChange { object, from: Zone::Stack, .. } if *object == copy
        )));
        (0..history.len())
            .find(|&at| {
                matches!(history.get(at),
                    Some(CommittedEvent::PrepareCopyCeasedV1 { stack_item_id }) if *stack_item_id == cast)
            })
            .expect("the prepared copy ceased by its cast identity")
    };
    let mut wrong = Vec::new();
    for &(name, stifled, elsewhere) in cases {
        assert!(!(stifled && elsewhere));
        assert!(!later.prunes() || elsewhere);
        assert!(!(later.returns_own() || later == DeltaSpellV1::PreparedResponse) || stifled);
        let mut game = ready_v1(actor);
        let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
        let nantuko = put(&mut game, actor, "Springheart Nantuko", Zone::Hand);
        add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        act_v1(&mut game, Action::CastSpell(nantuko));
        act_v1(&mut game, Action::ChooseSpellMode(1));
        settle_choosing_v1(&mut game, Some(elves));
        if stifled {
            springheart_landfall_v1(&mut game, actor, false);
        }
        run_until_v1(&mut game, |g, d| main(g, d, caster), |_, _| None);
        // Emeritus of Ideation enters prepared for the caster, its Ancestral
        // Recall copy waiting in exile.
        let prepared = later.prepares().then(|| {
            let emeritus = put(&mut game, caster, "Emeritus of Ideation", Zone::Hand);
            add_mana_v1(&mut game, caster, &[(ManaColor::U, 2), (ManaColor::C, 3)]);
            cast_v1(&mut game, emeritus, &[]);
            settle_choosing_v1(&mut game, None);
            assert_eq!(game.objects.get(emeritus).zone, Zone::Battlefield);
            game.exile
                .iter()
                .copied()
                .find(|&id| game.objects.get(id).name == "Ancestral Recall")
                .expect("Emeritus of Ideation enters prepared")
        });
        // The caster's own creature card, in its graveyard since before
        // Animate Dead's cast, and Recurring Nightmare with its sacrifice.
        let own = later
            .returns_own()
            .then(|| put(&mut game, caster, "Gurmag Angler", Zone::Graveyard));
        let nightmare = (later == DeltaSpellV1::LaterNightmare).then(|| {
            (
                put(&mut game, caster, "Recurring Nightmare", Zone::Battlefield),
                put(&mut game, caster, "Llanowar Elves", Zone::Battlefield),
            )
        });
        let delta = put(&mut game, actor, "Polluted Delta", Zone::Battlefield);
        let island = put(&mut game, actor, "Island", Zone::Library);
        let arbor = put(&mut game, actor, "Dryad Arbor", Zone::Graveyard);
        // Keep the Guide target in the actor's graveyard even when the
        // later spell returns the caster's own zero-value creature.
        let second_arbor = (later == DeltaSpellV1::ReanimateArbor)
            .then(|| put(&mut game, caster, "Dryad Arbor", Zone::Graveyard));
        let angler = (stifled || elsewhere).then(|| {
            let owner = if later == DeltaSpellV1::SuppressedGuide {
                caster
            } else {
                actor
            };
            put(&mut game, owner, "Gurmag Angler", Zone::Graveyard)
        });
        let second = (later == DeltaSpellV1::LaterGuide || later == DeltaSpellV1::SuppressedGuide)
            .then(|| put(&mut game, caster, "Karmic Guide", Zone::Hand));
        let target = if stifled { angler.unwrap() } else { arbor };
        let enchanted = if elsewhere { angler.unwrap() } else { arbor };
        let answer = put(&mut game, actor, response, Zone::Hand);
        let guide =
            (response == "Flash").then(|| put(&mut game, actor, "Karmic Guide", Zone::Hand));
        let waiting = put(&mut game, caster, "Animate Dead", Zone::Hand);
        add_mana_v1(&mut game, caster, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
        cast_v1(&mut game, waiting, &[Target::Object(enchanted)]);
        if guide.is_some() {
            add_mana_v1(&mut game, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
        } else {
            add_mana_v1(&mut game, actor, &[(ManaColor::B, 1), (ManaColor::C, 2)]);
        }
        run_until_v1(
            &mut game,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && state.stack.last().is_some_and(|item| {
                        item.source == waiting
                            && item.kind == crate::state::StackItemKind::TriggeredAbility
                    })
            },
            |_, _| None,
        );
        if let Some(guide) = guide {
            r10_flash_guide_v1(&mut game, actor, waiting, answer, guide, target);
        } else {
            cast_v1(&mut game, answer, &[]);
            let target = Target::Object(target);
            run_until_v1(
                &mut game,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state.stack.iter().any(|item| item.source == waiting)
                        && state.stack.last().is_some_and(|item| {
                            item.source == answer
                                && item.kind == crate::state::StackItemKind::TriggeredAbility
                                && item.targets == [target]
                        })
                },
                |_, decision| match decision {
                    Decision::ChooseTargets {
                        spell,
                        legal_targets,
                        ..
                    } if *spell == answer && legal_targets.contains(&target) => {
                        Some(Action::ChooseTarget(target))
                    }
                    _ => None,
                },
            );
        }
        assert_eq!(game.objects.get(arbor).zone, Zone::Graveyard);
        let trigger = game.stack.last().unwrap().v4.stack_item_id;
        let counter = if stifled {
            let stifle = put(&mut game, caster, "Stifle", Zone::Hand);
            add_mana_v1(&mut game, caster, &[(ManaColor::U, 1)]);
            run_until_v1(
                &mut game,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state
                            .stack
                            .last()
                            .is_some_and(|item| item.v4.stack_item_id == trigger)
                },
                |_, _| None,
            );
            cast_stifle_v1(&mut game, stifle, trigger);
            Some(stifle)
        } else {
            add_mana_v1(&mut game, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
            None
        };
        // A completed response after Stifle, before Animate Dead's return:
        // the prepared Recall, which ceases rather than moving its card.
        let response = (later == DeltaSpellV1::PreparedResponse).then(|| {
            let stifle = counter.expect("Stifle first");
            let copy = prepared.expect("the prepared Recall");
            run_until_v1(
                &mut game,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state.objects.get(stifle).zone == Zone::Graveyard
                        && state.objects.get(arbor).zone == Zone::Graveyard
                        && state.stack.last().is_some_and(|item| item.source == waiting)
                },
                |_, _| None,
            );
            add_mana_v1(&mut game, caster, &[(ManaColor::U, 1)]);
            cast_v1(&mut game, copy, &[Target::Player(caster)]);
            copy
        });
        // A response that has already finished leaves the Aura free to
        // return the Angler, even though the spell was cast after entry.
        let intervening = later.waits().then(|| {
            assert!(elsewhere);
            run_until_v1(
                &mut game,
                |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                        && state.objects.get(arbor).zone == Zone::Battlefield
                        && state.stack.last().is_some_and(|item| item.source == waiting)
                },
                |_, _| None,
            );
            if later == DeltaSpellV1::SuppressedGuide {
                let thrull = put(&mut game, caster, "Doorkeeper Thrull", Zone::Hand);
                add_mana_v1(&mut game, caster, &[(ManaColor::W, 1), (ManaColor::C, 1)]);
                cast_v1(&mut game, thrull, &[]);
                run_until_v1(
                    &mut game,
                    |state, decision| {
                        state.objects.get(thrull).zone == Zone::Battlefield
                            && matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == caster)
                            && state.stack.last().is_some_and(|item| item.source == waiting)
                    },
                    |_, _| None,
                );
                let flash = put(&mut game, caster, "Flash", Zone::Hand);
                let second = second.unwrap();
                add_mana_v1(&mut game, caster, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
                cast_v1(&mut game, flash, &[]);
                run_until_v1(
                    &mut game,
                    |state, decision| {
                        state.objects.get(flash).zone == Zone::Graveyard
                            && matches!(decision, Decision::CastSpellOrPass { .. })
                            && state.stack.last().is_some_and(|item| item.source == waiting)
                    },
                    |_, decision| match decision {
                        Decision::ChooseEffectTargets { source, legal_targets, .. }
                            if *source == flash && legal_targets.contains(&Target::Object(second)) =>
                            Some(Action::ChooseEffectTarget(Target::Object(second))),
                        Decision::ChooseEffectOption { source, .. } if *source == flash =>
                            Some(Action::ChooseEffectOption(1)),
                        Decision::ChooseTargets { spell, .. } if *spell == second =>
                            panic!("Thrull should have suppressed the second Guide"),
                        _ => None,
                    },
                );
                assert_eq!(game.objects.get(enchanted).zone, Zone::Graveyard);
                assert_eq!(game.objects.get(second).zone, Zone::Graveyard);
                assert!(moves(&game, thrull)[0] < moves(&game, second)[0]);
                assert!(moves(&game, second)[1] < moves(&game, flash)[0]);
                assert!(!game.engine.event_history.iter().any(|row| matches!(
                    row, CommittedEvent::SpellCast { spell, .. } if *spell == second
                )));
                return flash;
            }
            if let Some(copy) = prepared {
                add_mana_v1(&mut game, caster, &[(ManaColor::U, 1)]);
                cast_v1(&mut game, copy, &[Target::Player(caster)]);
                return copy;
            }
            let spell = put(&mut game, caster, "Dark Ritual", Zone::Hand);
            add_mana_v1(&mut game, caster, &[(ManaColor::B, 1)]);
            cast_v1(&mut game, spell, &[]);
            spell
        });
        settle_choosing_v1(&mut game, None);
        // The actual controllers and order of the returns.
        let live = game.objects.get(arbor);
        assert_eq!(live.zone, Zone::Battlefield);
        assert_eq!(live.controller, if stifled { caster } else { actor });
        let entry = moves(&game, arbor)[0];
        if let Some(stifle) = counter {
            assert!(moves(&game, answer)[0] < moves(&game, stifle)[0]);
            assert!(moves(&game, stifle)[0] < entry);
        }
        if let Some(copy) = response {
            let end = ceased(&game, copy);
            let stifle = counter.unwrap();
            assert!(*moves(&game, stifle).last().unwrap() < end && end < entry);
        }
        let host = if elsewhere {
            angler
        } else {
            stifled.then_some(arbor)
        };
        let pairs = game.eternal_v1.as_ref().unwrap().e7a.animated.clone();
        let aura = game.objects.get(waiting);
        if let Some(host) = host {
            // Attached to the card its own trigger returned.
            assert_eq!(game.objects.get(host).zone, Zone::Battlefield);
            assert_eq!(game.objects.get(host).controller, caster);
            assert_eq!(pairs, vec![(link(&game, waiting), link(&game, host))]);
            assert_eq!(aura.zone, Zone::Battlefield);
            assert_eq!(aura.v4.attached_to, Some(link(&game, host)));
        } else {
            assert!(pairs.is_empty());
            assert_eq!(aura.zone, Zone::Graveyard);
        }
        if let Some(angler) = angler {
            let returned = moves(&game, angler);
            if elsewhere {
                assert!(entry < returned[0]);
                if let Some(response_spell) = intervening {
                    let end = match prepared {
                        Some(_) => ceased(&game, response_spell),
                        None => moves(&game, response_spell)[0],
                    };
                    assert!(entry < end && end < returned[0]);
                }
            } else {
                assert!(returned.is_empty());
            }
        }
        let receipts = token_receipts_v1(&game);
        let &[(_, paid, created)] = receipts.as_slice() else {
            panic!("one paid copy: {receipts:?}");
        };
        assert_eq!(created < entry, stifled);
        if host.is_none() {
            // The Guide's return lost the Aura at once, before the copy.
            let left = moves(&game, waiting)[1];
            assert!(entry < left && left < created);
        }
        let returns_angler = matches!(later, DeltaSpellV1::ReanimateAngler | DeltaSpellV1::Exhume);
        if returns_angler || second_arbor.is_some() {
            assert!(stifled && !elsewhere);
            let other = second_arbor.unwrap_or_else(|| angler.unwrap());
            run_until_v1(&mut game, |g, d| main(g, d, caster), |_, _| None);
            let exhume = later == DeltaSpellV1::Exhume;
            let card = if exhume { "Exhume" } else { "Reanimate" };
            let spell = put(&mut game, caster, card, Zone::Hand);
            add_mana_v1(
                &mut game,
                caster,
                &[(ManaColor::B, if exhume { 2 } else { 1 })],
            );
            let before = game.engine.event_history.len();
            if exhume {
                cast_v1(&mut game, spell, &[]);
                settle_choosing_v1(&mut game, Some(other));
            } else {
                cast_v1(&mut game, spell, &[Target::Object(other)]);
                settle_choosing_v1(&mut game, None);
            }
            let returned = moves(&game, other)[0];
            let resolved = moves(&game, spell)[0];
            assert!(entry < before && before < returned && returned < resolved);
            let history = &game.engine.event_history;
            assert!(history[before..returned].iter().any(|row| {
                matches!(row, CommittedEvent::SpellCast { spell: id, .. } if *id == spell)
            }));
            let losses: Vec<_> = history[returned + 1..resolved]
                .iter()
                .filter_map(|row| match row {
                    CommittedEvent::LifeLoss { player, amount } => Some((*player, *amount)),
                    _ => None,
                })
                .collect();
            if later == DeltaSpellV1::ReanimateAngler {
                assert_eq!(losses, vec![(caster, 7)]);
            } else {
                assert!(losses.is_empty());
            }
            assert_eq!(
                game.objects.get(other).controller,
                if exhume { actor } else { caster }
            );
            assert_eq!(
                game.objects.get(waiting).v4.attached_to,
                Some(link(&game, arbor))
            );
        }
        // Later in that main phase the caster returns its own creature card
        // by Recurring Nightmare or by a cast Karmic Guide's trigger.
        if let Some(own) = own {
            run_until_v1(&mut game, |g, d| main(g, d, caster), |_, _| None);
            let before = game.engine.event_history.len();
            if let Some((nightmare, fodder)) = nightmare {
                activate_v1(&mut game, nightmare, 0, &[Target::Object(own)]);
                match next_v1(&mut game) {
                    Decision::ChooseCostTargets { candidates, .. }
                        if candidates.contains(&fodder) =>
                    {
                        act_v1(&mut game, Action::ChooseCostTarget(fodder));
                    }
                    other => panic!("expected Recurring Nightmare's sacrifice, got {other:?}"),
                }
                settle_choosing_v1(&mut game, None);
                assert_eq!(game.objects.get(fodder).zone, Zone::Graveyard);
                assert_eq!(game.objects.get(nightmare).zone, Zone::Hand);
            } else {
                let guide = second.unwrap();
                add_mana_v1(&mut game, caster, &[(ManaColor::W, 2), (ManaColor::C, 3)]);
                cast_v1(&mut game, guide, &[]);
                settle_choosing_v1(&mut game, Some(own));
                assert_eq!(game.objects.get(guide).zone, Zone::Battlefield);
                assert!(before < moves(&game, guide)[0]);
                let cast = (before..moves(&game, guide)[0])
                    .find_map(|i| match game.engine.event_history.get(i) {
                        Some(CommittedEvent::PublishedCastIdentityV1 { receipt })
                            if receipt.spell == guide =>
                        {
                            Some(receipt)
                        }
                        _ => None,
                    })
                    .expect("the second Guide was cast");
                assert_eq!(cast.origin_zone, Zone::Hand);
                assert_eq!(
                    crate::copy_entry_v1::zone_and_zcc_from(&game, guide, entry + 1),
                    Some((Zone::Hand, cast.origin_zone_change_count))
                );
            }
            let returned = moves(&game, own)[0];
            assert!(entry < before && before < returned);
            assert_eq!(game.objects.get(own).zone, Zone::Battlefield);
            assert_eq!(game.objects.get(own).controller, caster);
            // Still attached to the Arbor its own trigger returned.
            assert_eq!(
                game.objects.get(waiting).v4.attached_to,
                Some(link(&game, arbor))
            );
        }
        // Later in that main phase the actor cracks Polluted Delta, and
        // the Island's landfall makes a Green Insect.
        run_until_v1(
            &mut game,
            |state, decision| {
                matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == actor)
                    && state.active_player == caster
                    && state.step == Step::Main1
                    && state.stack.is_empty()
                    && state.engine.pending_triggers.is_empty()
            },
            |_, _| None,
        );
        let Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } = next_v1(&mut game)
        else {
            panic!("the actor's priority");
        };
        let &(_, index) = activatable_abilities
            .iter()
            .find(|(source, _)| *source == delta)
            .expect("Polluted Delta's ability");
        activate_v1(&mut game, delta, index, &[]);
        run_until_v1(&mut game, idle_v1, |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(island)) =>
            {
                Some(Action::ChooseTarget(Target::Object(island)))
            }
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(island)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(island)))
            }
            // Springheart Nantuko's landfall: decline, for the Insect.
            Decision::ChooseEffectOption {
                player,
                option_count: 2,
                ..
            } if *player == actor => Some(Action::ChooseEffectOption(1)),
            _ => None,
        });
        assert_eq!(game.active_player, caster);
        assert_eq!(game.step, Step::Main1);
        assert_eq!(game.objects.get(delta).zone, Zone::Graveyard);
        assert_eq!(game.objects.get(island).zone, Zone::Battlefield);
        assert_eq!(game.objects.get(island).controller, actor);
        let cracked = moves(&game, delta)[0];
        let fetched = moves(&game, island)[0];
        let insects: Vec<usize> = game
            .engine
            .event_history
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                matches!(row, CommittedEvent::CreateToken { token_def, controller, .. }
                    if *token_def == insect_def && *controller == actor)
            })
            .map(|(at, _)| at)
            .collect();
        let &[insect] = insects.as_slice() else {
            panic!("one Green Insect: {insects:?}");
        };
        assert!(entry < cracked && cracked < fetched && fetched < insect);
        assert!(!game.engine.event_history[entry + 1..=insect]
            .iter()
            .any(crate::copy_entry_v1::is_step_boundary));
        assert_eq!(
            token_receipts_v1(&game),
            receipts,
            "no receipt names the Insect"
        );
        run_until_v1(&mut game, |g, d| main(g, d, actor), |_, _| None);
        if guide.is_none() {
            assert_eq!(game.objects.get(answer).zone, Zone::Graveyard);
        }
        let bolt = put(&mut game, actor, "Lightning Bolt", Zone::Hand);
        add_mana_v1(&mut game, actor, &[(ManaColor::R, 1)]);
        cast_v1(&mut game, bolt, &[Target::Object(arbor)]);
        settle_choosing_v1(&mut game, None);
        assert_eq!(game.objects.get(arbor).zone, Zone::Graveyard);
        // Then the Angler dies too, so the Aura falls and its pair is
        // pruned before the restore.
        if later.prunes() {
            let host = angler.unwrap();
            let removal = put(&mut game, actor, "Cast Down", Zone::Hand);
            add_mana_v1(&mut game, actor, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
            cast_v1(&mut game, removal, &[Target::Object(host)]);
            settle_choosing_v1(&mut game, None);
            assert_eq!(game.objects.get(host).zone, Zone::Graveyard);
        }
        let history = &game.engine.event_history;
        let boundary = (entry + 1..history.len())
            .find(|&at| {
                history
                    .get(at)
                    .is_some_and(crate::copy_entry_v1::is_step_boundary)
            })
            .unwrap();
        assert!(insect < boundary);
        let killed = r9e_moves_v1(&game, arbor, entry + 1..history.len())[0];
        assert!(boundary < killed);
        let fell = r9e_moves_v1(&game, waiting, entry + 1..history.len());
        match (host, elsewhere) {
            (Some(host), true) if later.prunes() => {
                // On the Angler its trigger returned through that step, it
                // fell after the Angler died, and the pair is gone.
                let died = r9e_moves_v1(&game, host, boundary..history.len());
                assert_eq!(died.len(), 1);
                assert_eq!(fell.len(), 1);
                assert!(killed < died[0] && died[0] < fell[0]);
                assert!(moves(&game, host)[0] < boundary);
                assert_eq!(game.objects.get(waiting).zone, Zone::Graveyard);
                assert!(game.eternal_v1.as_ref().unwrap().e7a.animated.is_empty());
            }
            (Some(host), true) => {
                // Still on the Angler its trigger returned in that step.
                assert!(fell.is_empty());
                assert_eq!(game.objects.get(host).zone, Zone::Battlefield);
                assert_eq!(
                    game.objects.get(waiting).v4.attached_to,
                    Some(link(&game, host))
                );
                assert!(moves(&game, host)[0] < boundary);
            }
            (Some(_), false) => {
                // Attached through that step, it fell after the Arbor.
                assert_eq!(game.objects.get(waiting).zone, Zone::Graveyard);
                assert!(game.eternal_v1.as_ref().unwrap().e7a.animated.is_empty());
                assert!(killed < fell[0]);
                let zone = if returns_angler {
                    Zone::Battlefield
                } else {
                    Zone::Graveyard
                };
                assert_eq!(game.objects.get(angler.unwrap()).zone, zone);
            }
            (None, _) => assert!(fell[0] < created),
        }
        // The actor's tokens in that step: the Insect, after the paid copy
        // when the Guide made the return.
        let step_tokens = history[entry + 1..boundary]
            .iter()
            .filter(|row| {
                matches!(row, CommittedEvent::CreateToken { controller, .. } if *controller == actor)
            })
            .count();
        assert_eq!(step_tokens, if stifled { 1 } else { 2 });
        let extra = |state: &GameState| {
            let mut altered = state.clone();
            crate::event::propose_and_commit(
                &mut altered,
                crate::event::ProposedEvent::create_token(insect_def, actor),
            );
            altered
        };
        let finished = reanimated_v1(&game, actor, paid);
        finished_verdicts_v1(
            &mut wrong,
            name,
            &finished,
            &[("unexplained Insect", &extra)],
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 12a of PR #1173 (rulings 1511-1518): `game` with `object`'s owner
/// set to `owner`, nothing else changed.
fn r12a_owned_by_v1(game: &GameState, object: ObjectId, owner: PlayerId) -> GameState {
    let mut altered = game.clone();
    altered.objects.get_mut(object).owner = owner;
    altered
}

/// Round 12a: `game` saved to bytes and restored from them.
fn r12a_round_trip_v1(game: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(game).unwrap()).unwrap()
}

/// Round 12a: `game` with the receipt of `token` recording `prototyped`,
/// its other values unchanged.
fn r12a_prototyped_v1(game: &GameState, token: ObjectId, prototyped: bool) -> GameState {
    let mut values = token_receipt_json_v1(game, token)["values"].clone();
    values["prototyped"] = prototyped.into();
    with_token_record_field_v1(game, token, "values", values)
}

/// Round 12a: the history position of the creation that the receipt of
/// `token` names.
fn r12a_created_at_v1(game: &GameState, token: ObjectId) -> Option<usize> {
    token_receipt_json_v1(game, token)["create_at"]
        .as_u64()
        .and_then(|at| usize::try_from(at).ok())
}

/// Round 12a: the facts of the owner game: the creation that the receipt
/// of `token` names was made for `actor`, who owns and controls `token`
/// (generation 0) on the battlefield. A summary, or how they differ.
fn r12a_owner_facts_v1(
    game: &GameState,
    actor: PlayerId,
    token: ObjectId,
) -> Result<String, String> {
    let created_for =
        r12a_created_at_v1(game, token).and_then(|at| match game.engine.event_history.get(at) {
            Some(CommittedEvent::CreateToken {
                object, controller, ..
            }) if *object == token => Some(*controller),
            _ => None,
        });
    let live = game.objects.get(token);
    if created_for != Some(actor)
        || live.owner != actor
        || live.controller != actor
        || live.zone != Zone::Battlefield
        || live.zone_change_count != 0
    {
        return Err(format!(
            "created for {created_for:?}, owner {:?}, controller {:?}, zone {:?}",
            live.owner, live.controller, live.zone
        ));
    }
    Ok(
        "the second paid copy was created for the actor, who owns and controls it on the \
         battlefield"
            .to_string(),
    )
}

/// Round 12a of PR #1173 (rulings 1511-1518; finding 6 of the review at
/// ffb7a3db2): an unselected paid token's owner, in the round 11a game:
/// two landfalls on later turns each make one paid copy of the Green
/// Insect that Springheart Nantuko is bestowed on, and the reanimated
/// Phyrexian Metamorph copies the first. The creation makes the token's
/// owner the controller its `CreateToken` row records (`event.rs`), and
/// nothing reassigns an owner, so a save whose token another player owns
/// contradicts its retained creation, live or departed.
///
/// - R12a facts 1: the second paid copy was created for the actor, who
///   owns and controls it on the battlefield.
/// - R12a 1 (held): the genuine game.
/// - R12a 2 (refused) and 3 (held): the second, unselected live token owned
///   by the opponent, its controller, creation and receipt unchanged; then
///   restored.
/// - R12a 4 (held) and 5 (refused): the genuine game and that altered one,
///   each saved to bytes and restored.
/// - R12a 6 (held): that game after Lightning Bolt killed the second paid
///   copy.
/// - R12a 7 (refused) and 8 (held): that departed game with the second
///   token owned by the opponent; then restored.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round12a_eternal_unselected_token_owner() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let (mut state, _, _) = springheart_on_its_insect_v1(actor, false);
    next_turn_landfall_v1(&mut state, actor);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, first, _), (_, second, _)] = receipts.as_slice() else {
        panic!("expected two paid copies, got {receipts:?}");
    };
    let (first, second) = (*first, *second);
    let finished = reanimated_v1(&state, actor, first);
    r11a_fact_v1(
        &mut wrong,
        "R12a facts 1",
        finished
            .as_ref()
            .map_err(|reason| format!("not reached: {reason}"))
            .and_then(|game| r12a_owner_facts_v1(game, actor, second)),
    );
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| game.clone();
    let disowned: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_owned_by_v1(game, second, opponent);
    let restored: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        r12a_owned_by_v1(&r12a_owned_by_v1(game, second, opponent), second, actor)
    };
    let saved: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_round_trip_v1(game);
    let disowned_saved: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_round_trip_v1(&r12a_owned_by_v1(game, second, opponent));
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        Some(0),
        &[
            (
                "R12a 1: the Metamorph copying the first paid copy, the second unselected and \
                 live",
                unchanged,
                false,
            ),
            (
                "R12a 2: that game, the second token owned by the opponent",
                disowned,
                true,
            ),
            (
                "R12a 3: that game, the second token owned by the opponent, then restored",
                restored,
                false,
            ),
            ("R12a 4: that game saved and restored", saved, false),
            (
                "R12a 5: that game, the second token owned by the opponent, saved and restored",
                disowned_saved,
                true,
            ),
        ],
    );
    let departed = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r11a_bolted_v1(game, actor, second));
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        Some(0),
        &[
            (
                "R12a 6: that game after Lightning Bolt killed the second paid copy",
                unchanged,
                false,
            ),
            (
                "R12a 7: that departed game, the second token owned by the opponent",
                disowned,
                true,
            ),
            (
                "R12a 8: that departed game, the second token owned by the opponent, then \
                 restored",
                restored,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 12a: `actor` casts Boulderbranch Golem, prototyped ({3}{G}, a
/// green 3/3) or normally ({7}, a colorless 6/5), choosing that mode if
/// asked, and the game plays on until idle, its life gain resolved.
/// Returns the Golem.
fn r12a_golem_v1(state: &mut GameState, actor: PlayerId, prototyped: bool) -> ObjectId {
    use crate::engine::CastMode;
    let golem = put(state, actor, "Boulderbranch Golem", Zone::Hand);
    let mode = if prototyped {
        CastMode::Alternative
    } else {
        CastMode::Normal
    };
    let mana: &[(ManaColor, u8)] = if prototyped {
        &[(ManaColor::G, 1), (ManaColor::C, 3)]
    } else {
        &[(ManaColor::C, 7)]
    };
    add_mana_v1(state, actor, mana);
    cast_v1(state, golem, &[]);
    run_until_v1(state, idle_v1, |_, decision| {
        matches!(decision, Decision::ChooseCastMode { .. }).then_some(Action::ChooseCastMode(mode))
    });
    assert_eq!(state.objects.get(golem).zone, Zone::Battlefield);
    assert_eq!(
        crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(state, golem),
        prototyped,
        "the Golem's prototype status"
    );
    golem
}

/// Round 12a: Springheart Nantuko bestowed on a Boulderbranch Golem cast
/// prototyped or normally; a paid landfall copy of the Golem this turn and
/// another on `actor`'s next turn, singleton batches each with its own
/// receipt; then the reanimated Phyrexian Metamorph copies the first in
/// that turn. Returns that game or why there is none, the Golem and the
/// two paid copies.
fn r12a_golem_copies_v1(
    actor: PlayerId,
    prototyped: bool,
) -> (Result<GameState, String>, ObjectId, ObjectId, ObjectId) {
    let mut state = ready_v1(actor);
    let golem = r12a_golem_v1(&mut state, actor, prototyped);
    let nantuko = put(&mut state, actor, "Springheart Nantuko", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(
        next_v1(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    act_v1(&mut state, Action::CastSpell(nantuko));
    assert!(matches!(
        next_v1(&mut state),
        Decision::ChooseSpellMode { .. }
    ));
    act_v1(&mut state, Action::ChooseSpellMode(1));
    settle_choosing_v1(&mut state, Some(golem));
    assert_eq!(
        state
            .objects
            .get(nantuko)
            .v4
            .attached_to
            .map(|link| link.object),
        Some(golem),
        "Nantuko bestowed on the Golem"
    );
    springheart_landfall_v1(&mut state, actor, false);
    next_turn_landfall_v1(&mut state, actor);
    let receipts = token_receipts_v1(&state);
    let [(_, first, _), (_, second, _)] = receipts.as_slice() else {
        panic!("expected two paid Golem copies, got {receipts:?}");
    };
    let (first, second) = (*first, *second);
    (reanimated_v1(&state, actor, first), golem, first, second)
}

/// Round 12a: the facts of a paid Golem game: the receipt of `token` names
/// `donor` as its donor and records `prototyped`; `token` (generation 0)
/// and `donor` are on the battlefield face up, owned and controlled by
/// `actor`, each prototyped exactly when `prototyped`; and no upkeep began
/// after the creation. A summary, or how they differ.
fn r12a_golem_facts_v1(
    game: &GameState,
    actor: PlayerId,
    token: ObjectId,
    donor: ObjectId,
    prototyped: bool,
) -> Result<String, String> {
    let receipt = token_receipt_json_v1(game, token);
    let standing = |object: ObjectId| {
        let live = game.objects.get(object);
        live.zone == Zone::Battlefield
            && live.v4.face_down_v1.is_none()
            && live.owner == actor
            && live.controller == actor
            && crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(game, object) == prototyped
    };
    let quiet = r12a_created_at_v1(game, token).is_some_and(|from| {
        !game
            .engine
            .event_history
            .iter()
            .enumerate()
            .any(|(at, row)| at > from && matches!(row, CommittedEvent::UpkeepBegan { .. }))
    });
    if receipt["donor"]["object"].as_u64() != Some(u64::from(donor.0))
        || receipt["values"]["prototyped"].as_bool().unwrap_or(false) != prototyped
        || game.objects.get(token).zone_change_count != 0
        || !standing(token)
        || !standing(donor)
        || !quiet
    {
        return Err(format!("the second paid copy's receipt: {receipt}"));
    }
    Ok(format!(
        "the second receipt names the Golem as its donor and records prototyped {prototyped}; \
         its token and the Golem are on the battlefield face up under their owner, each \
         prototyped {prototyped}, and no upkeep began after the creation"
    ))
}

/// Round 12a: `game` after Cast Down from `actor` destroyed `target`, or
/// why there is none: the engine's halt (a refusal of genuine play) or a
/// setup failure (`r11a_bolted_v1`, for a creature Lightning Bolt does not
/// kill).
fn r12a_cast_down_v1(
    game: &GameState,
    actor: PlayerId,
    target: ObjectId,
) -> Result<GameState, String> {
    let mut destroyed = game.clone();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cast_down = put(&mut destroyed, actor, "Cast Down", Zone::Hand);
        add_mana_v1(
            &mut destroyed,
            actor,
            &[(ManaColor::B, 1), (ManaColor::C, 1)],
        );
        cast_v1(&mut destroyed, cast_down, &[Target::Object(target)]);
        settle_choosing_v1(&mut destroyed, None);
    })) {
        Ok(()) if destroyed.objects.get(target).zone == Zone::Battlefield => {
            Err("setup: Cast Down's target survived".into())
        }
        Ok(()) => Ok(destroyed),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            Err(match destroyed.engine.halted {
                Some(halt) => format!("the departure halted ({halt:?}; {first})"),
                None => format!("setup panic, not a halt: {first}"),
            })
        }
    }
}

/// Round 12a: `game` played on to the opponent's next main phase, where
/// the opponent casts Dack Fayden and its -2 gains control of `target`, an
/// artifact, or why there is none: the engine's halt or a setup failure.
fn r12a_dack_took_v1(
    game: &GameState,
    actor: PlayerId,
    target: ObjectId,
) -> Result<GameState, String> {
    let opponent = actor.opponent();
    let mut taken = game.clone();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let turn = taken.turn;
        run_until_v1(
            &mut taken,
            |state, decision| {
                state.active_player == opponent
                    && state.turn > turn
                    && state.step == Step::Main1
                    && idle_v1(state, decision)
                    && matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == opponent)
            },
            |_, _| None,
        );
        let dack = put(&mut taken, opponent, "Dack Fayden", Zone::Hand);
        add_mana_v1(
            &mut taken,
            opponent,
            &[(ManaColor::U, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
        );
        cast_v1(&mut taken, dack, &[]);
        settle_choosing_v1(&mut taken, None);
        activate_v1(&mut taken, dack, 1, &[Target::Object(target)]);
        settle_choosing_v1(&mut taken, None);
    })) {
        Ok(()) if taken.objects.get(target).controller != opponent => {
            Err("setup: Dack Fayden did not take the target".into())
        }
        Ok(()) => Ok(taken),
        Err(payload) => {
            let text = panic_text_v1(payload.as_ref());
            let first = text.lines().next().unwrap_or_default().to_string();
            Err(match taken.engine.halted {
                Some(halt) => format!("the control change halted ({halt:?}; {first})"),
                None => format!("setup panic, not a halt: {first}"),
            })
        }
    }
}

/// Round 12a of PR #1173 (rulings 1511-1518; finding 5 of the review at
/// ffb7a3db2): an unselected paid receipt's prototype status. Springheart
/// Nantuko is bestowed on a Boulderbranch Golem cast normally; a landfall
/// this turn and one on the actor's next turn each make one paid copy of
/// the Golem, and the reanimated Phyrexian Metamorph copies the first in
/// that next turn. The writer records the prototype status it captures
/// from each new token, which takes its donor's. A token or donor marked
/// prototyped at capture keeps that mark across phasing, including a turn
/// start. With no intervening change to its installed values, an unmarked
/// permanent was unmarked at capture too. A token's owner stays its
/// creation's controller when another player takes control of it.
///
/// - R12a facts 2: the second receipt names the Golem as its donor and
///   records it unprototyped; its token and the Golem are on the
///   battlefield face up under their owner, neither prototyped, and no
///   upkeep began after the creation.
/// - R12a 9 (held): the genuine game.
/// - R12a 10 (refused) and 11 (held): the second receipt's values
///   prototyped, which neither its live token nor the Golem is; then
///   restored.
/// - R12a 12 (held) and 13 (refused): the genuine game and that altered
///   one, each saved to bytes and restored.
/// - R12a 14 (held): that game after Cast Down destroyed the second paid
///   copy.
/// - R12a 15 (refused) and 16 (held): that departed game with the second
///   receipt's values prototyped, which the Golem, live and never
///   rewritten, is not; then restored.
/// - R12a facts 3: on the opponent's next turn its Dack Fayden's -2 took
///   control of the second paid copy, which the actor still owns.
/// - R12a 17 (held): that game, the token's controller changed.
/// - R12a 18 (refused) and 19 (held): that game with the second token
///   owned by the opponent, now its controller; then restored.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round12a_eternal_unselected_golem_prototype() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut wrong = Vec::new();
    let (finished, golem, _, second) = r12a_golem_copies_v1(actor, false);
    r11a_fact_v1(
        &mut wrong,
        "R12a facts 2",
        finished
            .as_ref()
            .map_err(|reason| format!("not reached: {reason}"))
            .and_then(|game| r12a_golem_facts_v1(game, actor, second, golem, false)),
    );
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| game.clone();
    let flipped: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_prototyped_v1(game, second, true);
    let restored: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        r12a_prototyped_v1(&r12a_prototyped_v1(game, second, true), second, false)
    };
    let saved: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_round_trip_v1(game);
    let flipped_saved: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_round_trip_v1(&r12a_prototyped_v1(game, second, true));
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        Some(0),
        &[
            (
                "R12a 9: the Metamorph copying the first paid Golem copy, the second \
                 unselected and live",
                unchanged,
                false,
            ),
            (
                "R12a 10: that game, the second receipt's values prototyped",
                flipped,
                true,
            ),
            (
                "R12a 11: that game, the second receipt's values prototyped, then restored",
                restored,
                false,
            ),
            ("R12a 12: that game saved and restored", saved, false),
            (
                "R12a 13: that game, the second receipt's values prototyped, saved and \
                 restored",
                flipped_saved,
                true,
            ),
        ],
    );
    let departed = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r12a_cast_down_v1(game, actor, second));
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        Some(0),
        &[
            (
                "R12a 14: that game after Cast Down destroyed the second paid copy",
                unchanged,
                false,
            ),
            (
                "R12a 15: that departed game, the second receipt's values prototyped",
                flipped,
                true,
            ),
            (
                "R12a 16: that departed game, the second receipt's values prototyped, then \
                 restored",
                restored,
                false,
            ),
        ],
    );
    let taken = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r12a_dack_took_v1(game, actor, second));
    r11a_fact_v1(
        &mut wrong,
        "R12a facts 3",
        taken
            .as_ref()
            .map_err(|reason| format!("not reached: {reason}"))
            .and_then(|game| {
                let live = game.objects.get(second);
                if live.zone == Zone::Battlefield
                    && live.owner == actor
                    && live.controller == opponent
                {
                    Ok(
                        "the opponent controls the second paid copy on the battlefield, and the \
                        actor still owns it"
                            .to_string(),
                    )
                } else {
                    Err(format!(
                        "owner {:?}, controller {:?}, zone {:?}",
                        live.owner, live.controller, live.zone
                    ))
                }
            }),
    );
    let disowned: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_owned_by_v1(game, second, opponent);
    let restored_owner: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        r12a_owned_by_v1(&r12a_owned_by_v1(game, second, opponent), second, actor)
    };
    r9e_edit_verdicts_v1(
        &mut wrong,
        &taken,
        Some(0),
        &[
            (
                "R12a 17: that game after the opponent's Dack Fayden took control of the \
                 second paid copy",
                unchanged,
                false,
            ),
            (
                "R12a 18: that game, the second token owned by the opponent, its controller",
                disowned,
                true,
            ),
            (
                "R12a 19: that game, the second token owned by the opponent, its controller, \
                 then restored",
                restored_owner,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Round 12a of PR #1173 (rulings 1511-1518; finding 5 of the review at
/// ffb7a3db2): the legitimate prototype. As in the unprototyped game, but
/// the Golem is cast prototyped ({3}{G}), so each paid copy is a prototyped
/// token whose receipt records it.
///
/// - R12a facts 4: the second receipt names the Golem as its donor and
///   records it prototyped; its token and the Golem are on the battlefield
///   face up under their owner, both prototyped, and no upkeep began after
///   the creation.
/// - R12a 20 (held): the genuine game.
/// - R12a 21 (refused) and 22 (held): the second receipt's values
///   unprototyped, which its live token and the Golem contradict; then
///   restored.
/// - R12a 23 (held): the genuine game saved to bytes and restored.
/// - R12a 24 (held): that game after Cast Down destroyed the second paid
///   copy.
/// - R12a 25 (refused) and 26 (held): that departed game with the second
///   receipt's values unprototyped, which the prototyped Golem, live and
///   never rewritten, contradicts; then restored.
///
/// Every check runs and prints its verdict; the test fails at the end on
/// any wrong one.
#[test]
fn flat_v9_round12a_eternal_prototyped_golem_copy() {
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    let (finished, golem, _, second) = r12a_golem_copies_v1(actor, true);
    r11a_fact_v1(
        &mut wrong,
        "R12a facts 4",
        finished
            .as_ref()
            .map_err(|reason| format!("not reached: {reason}"))
            .and_then(|game| r12a_golem_facts_v1(game, actor, second, golem, true)),
    );
    let unchanged: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| game.clone();
    let unflipped: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_prototyped_v1(game, second, false);
    let restored: &dyn Fn(&GameState, usize) -> GameState = &|game: &GameState, _: usize| {
        r12a_prototyped_v1(&r12a_prototyped_v1(game, second, false), second, true)
    };
    let saved: &dyn Fn(&GameState, usize) -> GameState =
        &|game: &GameState, _: usize| r12a_round_trip_v1(game);
    r9e_edit_verdicts_v1(
        &mut wrong,
        &finished,
        Some(0),
        &[
            (
                "R12a 20: the Metamorph copying the first prototyped Golem copy, the second \
                 unselected and live",
                unchanged,
                false,
            ),
            (
                "R12a 21: that game, the second receipt's values unprototyped",
                unflipped,
                true,
            ),
            (
                "R12a 22: that game, the second receipt's values unprototyped, then restored",
                restored,
                false,
            ),
            ("R12a 23: that game saved and restored", saved, false),
        ],
    );
    let departed = finished
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|game| r12a_cast_down_v1(game, actor, second));
    r9e_edit_verdicts_v1(
        &mut wrong,
        &departed,
        Some(0),
        &[
            (
                "R12a 24: that game after Cast Down destroyed the second paid copy",
                unchanged,
                false,
            ),
            (
                "R12a 25: that departed game, the second receipt's values unprototyped",
                unflipped,
                true,
            ),
            (
                "R12a 26: that departed game, the second receipt's values unprototyped, then \
                 restored",
                restored,
                false,
            ),
        ],
    );
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// A Golem's definition is for a physical card. The two paid copies
/// nevertheless remain token objects, even after Cast Down.
#[test]
fn flat_v9_round12i_eternal_paid_token_identity() {
    let actor = PlayerId::P0;
    let (copy, donor, _, second) = r12a_golem_copies_v1(actor, false);
    let game = copy.expect("the first paid Golem was copied");
    let at = r12a_created_at_v1(&game, second).expect("second token creation");
    let creation = game.engine.event_history.get(at).unwrap();
    assert!(matches!(
        creation,
        CommittedEvent::CreateToken { object, token_def, .. }
            if *object == second && *token_def == game.objects.get(donor).card_def
    ));
    assert!(!game.objects.get(donor).v4.is_token);
    let departed = r12a_cast_down_v1(&game, actor, second).expect("second token destroyed");
    let mut wrong = Vec::new();
    for (name, state) in [
        ("on the battlefield", &game),
        ("after Cast Down", &departed),
    ] {
        assert!(state.objects.get(second).v4.is_token);
        verdict_v1(&mut wrong, &format!("paid Golem {name}"), state, false);
        let mut changed = state.clone();
        changed.objects.get_mut(second).v4.is_token = false;
        verdict_v1(
            &mut wrong,
            &format!("token flag removed {name}"),
            &changed,
            true,
        );
        changed.objects.get_mut(second).v4.is_token = true;
        verdict_v1(
            &mut wrong,
            &format!("token flag restored {name}"),
            &changed,
            false,
        );
        let repeated = with_history_row_inserted_v1(
            state,
            state.engine.event_history.len(),
            serde_json::to_value(creation).unwrap(),
        );
        verdict_v1(
            &mut wrong,
            &format!("same object created twice {name}"),
            &repeated,
            true,
        );
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Vision Charm hides the token through the opponent's untap. The copy and
/// its original prototype status must still agree at the next visible turn.
#[test]
fn flat_v9_round12j_eternal_prototype_through_vision_charm() {
    use crate::eternal_pauper_pf2c_v1::is_prototyped_permanent;
    let actor = PlayerId::P0;
    let mut wrong = Vec::new();
    for prototype in [false, true] {
        let (copy, _, first, second) = r12a_golem_copies_v1(actor, prototype);
        let game = copy.expect("Metamorph copied the first paid Golem");
        for (token, overlay) in [(first, false), (second, true)] {
            let label = format!("Golem prototype={prototype}, Saheeli={overlay}");
            let original = live_link_v1(&game, token);
            let original_def = game.objects.get(token).card_def;
            let after = continued_v1(&game, |state| {
                assert_eq!(is_prototyped_permanent(state, token), prototype);
                if overlay {
                    let saheeli = put(state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
                    let model = put(state, actor, "Mind Stone", Zone::Battlefield);
                    add_mana_v1(
                        state,
                        actor,
                        &[(ManaColor::U, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
                    );
                    cast_v1(state, saheeli, &[]);
                    settle_choosing_v1(state, None);
                    saheeli_copy_v1(state, saheeli, token, model);
                    assert!(!is_prototyped_permanent(state, token));
                }
                let charm = put(state, actor, "Vision Charm", Zone::Hand);
                add_mana_v1(state, actor, &[(ManaColor::U, 1)]);
                cast_v1(state, charm, &[]);
                run_until_v1(state, idle_v1, |_, decision| match decision {
                    Decision::ChooseSpellMode { .. } => Some(Action::ChooseSpellMode(2)),
                    Decision::ChooseTargets { .. } => {
                        Some(Action::ChooseTarget(Target::Object(token)))
                    }
                    _ => None,
                });
                assert!(crate::state::object_is_phased_out(state, token));
                for player in [actor.opponent(), actor] {
                    let turn = state.turn;
                    run_until_v1(
                        state,
                        |game, d| {
                            game.active_player == player
                                && game.turn > turn
                                && game.step == Step::Main1
                                && idle_v1(game, d)
                        },
                        |_, _| None,
                    );
                    assert_eq!(live_link_v1(state, token), original);
                    assert_eq!(state.objects.get(token).card_def, original_def);
                    assert_eq!(
                        crate::state::object_is_phased_out(state, token),
                        player != actor
                    );
                    if player != actor {
                        assert!(!is_prototyped_permanent(state, token));
                    }
                }
                assert_eq!(state.objects.get(token).zone, Zone::Battlefield);
                if is_prototyped_permanent(state, token) != prototype {
                    return Err("the token changed prototype status when it phased in".into());
                }
                Ok(())
            });
            finished_verdicts_v1(
                &mut wrong,
                &label,
                &after,
                &[("unselected receipt reversed after the turn", &|game| {
                    r12a_prototyped_v1(game, second, !prototype)
                })],
            );
            if let Ok(returned) = after {
                let saved = r12a_round_trip_v1(&returned);
                verdict_v1(&mut wrong, &format!("{label} after reload"), &saved, false);
                let departed = r12a_cast_down_v1(&saved, actor, token)
                    .expect("Cast Down destroys the phased-in token");
                assert!(!crate::state::battlefield_incarnation_holds(
                    &departed, original
                ));
                verdict_v1(
                    &mut wrong,
                    &format!("{label} after departure"),
                    &departed,
                    false,
                );
            }
        }
    }
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}

/// Snapcaster grants Reanimate flashback. The Arbor is back in its owner's
/// graveyard at restore, so only the spent spell explains the paid copy.
#[test]
fn flat_v9_round12k_eternal_reanimate_arbor_with_flashback() {
    let actor = PlayerId::P0;
    let (result, arbor) = r10a_reanimated_arbor_v1(actor, Zone::Graveyard, false);
    let game = result.expect("the Arbor left after the paid landfall");
    let history = &game.engine.event_history;
    let (cast_at, spell) = history
        .iter()
        .enumerate()
        .find_map(|(at, row)| match row {
            CommittedEvent::PublishedCastIdentityV1 { receipt }
                if game.objects.get(receipt.spell).name == "Reanimate"
                    && receipt.origin_zone == Zone::Graveyard
                    && receipt.controller == actor =>
            {
                Some((at, receipt.spell))
            }
            _ => None,
        })
        .expect("Reanimate cast from the graveyard");
    let moves = r9e_moves_v1(&game, spell, cast_at..history.len());
    let &[resolved] = moves.as_slice() else {
        panic!("unexpected Reanimate moves {moves:?}");
    };
    assert!(matches!(
        history.get(resolved),
        Some(CommittedEvent::ZoneChange {
            from: Zone::Stack,
            to: Zone::Exile,
            ..
        })
    ));
    let arbor_moves = r9e_moves_v1(&game, arbor, cast_at..history.len());
    let &[entered, left] = arbor_moves.as_slice() else {
        panic!("unexpected Arbor moves {arbor_moves:?}");
    };
    let receipts = token_receipts_v1(&game);
    let &[(_, paid, created)] = receipts.as_slice() else {
        panic!("expected one paid copy, got {receipts:?}");
    };
    assert!(cast_at < entered && entered < resolved && resolved < created && created < left);
    assert!(!history[entered + 1..resolved]
        .iter()
        .any(|row| matches!(row, CommittedEvent::LifeLoss { .. })));
    let mut wrong = Vec::new();
    let label = "flashed-back Reanimate on the opponent's Arbor";
    let finished = reanimated_v1(&game, actor, paid);
    finished_verdicts_v1(
        &mut wrong,
        label,
        &finished,
        &[
            ("missing exile departure", &|state| {
                r9_unrelated_row_v1(state, resolved)
            }),
            ("extra Insect", &|state| {
                let mut altered = state.clone();
                let insect = crate::card_def::card_id_by_name(
                    crate::eternal_cube_c8b_v1::GREEN_INSECT_TOKEN,
                )
                .unwrap();
                crate::event::propose_and_commit(
                    &mut altered,
                    crate::event::ProposedEvent::create_token(insect, actor),
                );
                altered
            }),
        ],
    );
    finished_b21_verdict_v1(&mut wrong, label, actor, &finished);
    assert!(wrong.is_empty(), "wrong verdicts:\n{}", wrong.join("\n"));
}
