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
    let bolt_copy = chain_lightning_copy_at_v1(&mut state, actor, victim);
    let activation = provenance_identity_v1(&state, "SaheeliApplied");
    assert_renumbered_copy_entries_hold_v1(
        "saheeli-copy-entry-renumbering",
        actor,
        &state,
        (activation, last_cast_identity_v1(&state)),
        "SaheeliApplied",
        true,
        &[("a later targeted spell copy's identity", bolt_copy)],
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
/// the game then plays on until idle.
fn springheart_landfall_v1(state: &mut GameState, actor: PlayerId) {
    let forest = put(state, actor, "Forest", Zone::Hand);
    add_mana_v1(state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    assert!(matches!(next_v1(state), Decision::CastSpellOrPass { .. }));
    act_v1(state, Action::PlayLand(forest));
    settle_choosing_v1(state, None);
}

/// Review of PR #1173 at 8e79bfd27, finding 1. Elspeth, Storm Slayer
/// doubles Springheart Nantuko's landfall copy of the Llanowar Elves it
/// enchants: two sibling tokens share the trigger's identity in one creation
/// batch, and a reanimated Phyrexian Metamorph copies the first. The genuine
/// game holds live and under B21. A turn later a second landfall makes two
/// more copies, with the same producer and donor. The first token's record
/// moved onto the second trigger's identity is refused: a creation after a
/// purported sibling's receipt is another batch. A maximal saved creation
/// index is refused without an overflow.
#[test]
fn flat_v9_springheart_token_copies_share_an_identity_only_within_one_batch() {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::validate_retained;

    let actor = PlayerId::P0;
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

    springheart_landfall_v1(&mut state, actor);
    let first_batch = token_copies_v1(&state, actor, elves);
    assert_eq!(first_batch.len(), 2, "Elspeth doubles the copy");
    let trigger = provenance_identities_v1(&state, "TokenCopyCreated");
    assert!(
        matches!(trigger.as_slice(), [a, b] if a == b),
        "{trigger:?}"
    );
    let metamorph = reanimate_metamorph_copying_v1(&mut state, actor, first_batch[0]);
    assert_eq!(state.objects.get(metamorph).card_def, elves);
    let reanimate = last_cast_identity_v1(&state);
    assert_renumbered_copy_entries_hold_v1(
        "springheart-doubled-siblings-renumbering",
        actor,
        &state,
        (trigger[0], reanimate),
        "TokenCopyCreated",
        false,
        &[],
    );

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
    springheart_landfall_v1(&mut state, actor);
    let triggers = provenance_identities_v1(&state, "TokenCopyCreated");
    let [first, _, second, _] = triggers.as_slice() else {
        panic!("two doubled batches: {triggers:?}");
    };
    assert_ne!(first, second);
    validate_retained(&state).unwrap_or_else(|error| panic!("genuine: {error}"));

    let merged = with_token_record_field_v1(&state, first_batch[0], "stack_item", (*second).into());
    assert!(
        validate_retained(&merged).is_err(),
        "the first token's record moved onto the second trigger's identity"
    );
    let maximal = with_token_record_field_v1(&state, first_batch[0], "create_at", u64::MAX.into());
    assert!(
        validate_retained(&maximal).is_err(),
        "a maximal saved creation index"
    );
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
