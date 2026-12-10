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
    let activation = provenance_identity_v1(&state, "SaheeliApplied");
    assert_renumbered_copy_entries_hold_v1(
        "saheeli-copy-entry-renumbering",
        actor,
        &state,
        (activation, last_cast_identity_v1(&state)),
        "SaheeliApplied",
        true,
        &[],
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
    let trigger = provenance_identity_v1(&state, "TokenCopyCreated");
    assert_renumbered_copy_entries_hold_v1(
        "vaultborn-token-copy-entry-renumbering",
        actor,
        &state,
        (trigger, last_cast_identity_v1(&state)),
        "TokenCopyCreated",
        false,
        &[("a spell copy's identity", ritual_copy)],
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
    assert_renumbered_copy_entries_hold_v1(
        "land-animation-copy-entry-renumbering",
        actor,
        &state,
        (bolt_cast, animation),
        "LandAnimated",
        false,
        &[("a spell copy's identity", ritual_copy)],
    );
    assert_renumbered_copy_entries_hold_v1(
        "land-animation-copy-entry-renumbering-after",
        actor,
        &state,
        (animation, last_cast_identity_v1(&state)),
        "LandAnimated",
        false,
        &[("a spell copy's identity", ritual_copy)],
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
