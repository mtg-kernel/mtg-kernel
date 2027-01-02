//! A waiting Chandra copies the spell as it was most recently on the stack.
//! So do the spell's own casualty and replicate triggers.
use super::*;
use mtg_kernel::effect::EffectOp;
use mtg_kernel::ids::StackItemId;
use mtg_kernel::state::StackItem;

fn with_chandra(caster: PlayerId) -> (GameState, ObjectId) {
    let mut state = first_main(caster);
    let chandra = put(&mut state, caster, "Chandra, Hope's Beacon", Zone::Hand);
    pool(&mut state, caster, &[ManaColor::R; 2], 4);
    cast(&mut state, chandra, &[]);
    settled(&mut state);
    assert_eq!(state.objects.get(chandra).zone, Zone::Battlefield);
    (state, chandra)
}

pub(super) fn compare_replay(mut live: GameState, play: impl Fn(&mut GameState, bool)) {
    let mut replay = live.clone();
    play(&mut live, false);
    play(&mut replay, true);
    assert_eq!(live.state_hash(), replay.state_hash());
    assert_eq!(live, replay);
}

pub(super) fn checkpoint(state: &mut GameState, reload: bool) {
    if reload {
        let decision = next(state);
        let hash = state.state_hash();
        *state = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
        assert_eq!(state.state_hash(), hash);
        assert_eq!(next(state), decision);
    }
}

fn snapshot(trigger: &StackItem) -> &StackItem {
    let Some(EffectOp::CopySpellSnapshot { spell }) = &trigger.inline_effect else {
        panic!("expected Chandra's single copy trigger");
    };
    spell
}

fn redirect(
    state: &mut GameState,
    actor: PlayerId,
    name: &str,
    original: ObjectId,
    new_target: Target,
    reload: bool,
) {
    let spell = put(state, actor, name, Zone::Hand);
    pool(
        state,
        actor,
        &[ManaColor::U; 2],
        if name == "Commandeer" { 5 } else { 3 },
    );
    cast(state, spell, &[Target::Object(original)]);
    assert!(matches!(
        settle(state),
        Some(Decision::ChooseEffectTargets { player, source, legal_targets, can_finish: false, .. })
            if player == actor && source == spell && legal_targets.contains(&new_target)
    ));
    checkpoint(state, reload);
    act(state, Action::ChooseEffectTarget(new_target));
    priority(state);
    assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
    checkpoint(state, reload);
}

fn copy_choice(
    state: &mut GameState,
    chandra: ObjectId,
    original: ObjectId,
    inherited: StackTargetContractV4,
    replacement: Option<Target>,
    reload: bool,
) {
    let caster = state.objects.get(chandra).controller;
    let prompt = settle(state).expect("Chandra offers new targets");
    let Decision::ChooseEffectTargets {
        player,
        source,
        selected_count: 0,
        min_targets: 0,
        max_targets: 1,
        can_finish: true,
        legal_targets,
    } = prompt
    else {
        panic!("unexpected copy prompt {prompt:?}");
    };
    assert_eq!((player, source), (caster, chandra));
    let saved = snapshot(state.stack.last().unwrap());
    assert_eq!(saved.source, original);
    assert_eq!(saved.targets, [inherited.target()]);
    assert_eq!(saved.v4.target_contracts, [inherited]);
    let parent_controller = saved.controller;
    if let Some(row) = state.stack.iter().find(|row| row.source == original) {
        assert_eq!(saved, row);
    }
    let selected = if let Some(new) = replacement {
        assert!(legal_targets.contains(&new));
        StackTargetContractV4::try_capture(state, new).unwrap()
    } else {
        inherited
    };
    checkpoint(state, reload);
    act(
        state,
        replacement.map_or(Action::FinishEffectSelection, Action::ChooseEffectTarget),
    );
    priority(state);
    let copy = state.stack.last().unwrap();
    assert!(copy.is_copy);
    assert_eq!(copy.controller, caster);
    assert_eq!(copy.targets, [selected.target()]);
    assert_eq!(copy.v4.target_contracts, [selected]);
    let object = state.objects.get(copy.source);
    assert_eq!((object.owner, object.controller), (caster, caster));
    let origin = object.spell_copy_origin.unwrap();
    assert_eq!(
        (origin.parent, origin.parent_controller),
        (original, parent_controller)
    );
    checkpoint(state, reload);
    settled(state);
}

#[test]
fn counterspell_inherits_the_departed_bolt_or_changes_back_to_recall() {
    for caster in [P1, P0] {
        let opponent = caster.opponent();
        let (mut game, chandra) = with_chandra(caster);
        let recall = put(&mut game, opponent, "Ancestral Recall", Zone::Hand);
        pool(&mut game, opponent, &[ManaColor::U], 0);
        act(&mut game, Action::Pass);
        cast(&mut game, recall, &[Target::Player(opponent)]);
        act(&mut game, Action::Pass);
        let counter = put(&mut game, caster, "Counterspell", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::U; 2], 0);
        cast(&mut game, counter, &[Target::Object(recall)]);
        priority(&mut game);
        let [_, original, trigger] = game.stack.as_slice() else {
            panic!("expected Recall, Counterspell and Chandra's trigger");
        };
        assert_eq!(trigger.source, chandra);
        assert_eq!(snapshot(trigger), original);
        let frozen = trigger.inline_effect.clone();
        let at_cast = original.v4.target_contracts[0];
        let counter_id = original.v4.stack_item_id;
        let trigger_id = trigger.v4.stack_item_id;
        let recall_generation = game.objects.get(recall).zone_change_count;
        let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Player(opponent)]);
        priority(&mut game);
        let inherited = StackTargetContractV4::of_object(&game, bolt);
        let bolt_generation = game.objects.get(bolt).zone_change_count;
        let library = game.players[opponent.index()].library.len();
        for (countered, replace) in [(false, false), (false, true), (true, false), (true, true)] {
            compare_replay(game.clone(), |state, reload| {
                redirect(
                    state,
                    caster,
                    "Misdirection",
                    counter,
                    Target::Object(bolt),
                    reload,
                );
                let markers: Vec<_> = state
                    .engine
                    .event_history
                    .iter()
                    .filter_map(|event| match event {
                        event::CommittedEvent::Targeted {
                            target,
                            target_zone_change_count,
                            targeting_stack_item,
                            targeting_controller,
                        } if *targeting_stack_item == counter_id
                            || *targeting_stack_item == trigger_id =>
                        {
                            Some((
                                *targeting_stack_item,
                                *target,
                                *target_zone_change_count,
                                *targeting_controller,
                            ))
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    markers,
                    [
                        (counter_id, recall, recall_generation, caster),
                        (counter_id, bolt, bolt_generation, caster)
                    ]
                );
                pass_until(state, |s| s.objects.get(bolt).zone == Zone::Graveyard);
                assert_eq!(state.players[opponent.index()].life, 17);
                assert_eq!(state.objects.get(counter).zone, Zone::Stack);
                if countered {
                    counter_original(state, caster, counter);
                    // An older save kept the target from the cast. It still
                    // loads and copies that target, which counters Recall.
                    let mut old = state.clone();
                    old.stack.last_mut().unwrap().inline_effect = frozen.clone();
                    copy_choice(&mut old, chandra, counter, at_cast, None, reload);
                    assert_eq!(old.players[opponent.index()].library.len(), library);
                }
                checkpoint(state, reload);
                copy_choice(
                    state,
                    chandra,
                    counter,
                    inherited,
                    replace.then_some(Target::Object(recall)),
                    reload,
                );
                // Keeping the old Bolt makes the copy fizzle. Only
                // explicitly choosing Recall prevents its three draws.
                assert_eq!(
                    state.players[opponent.index()].library.len(),
                    library - if replace { 0 } else { 3 }
                );
                assert_eq!(state.objects.get(counter).zone, Zone::Graveyard);
                assert_eq!(state.objects.get(recall).zone, Zone::Graveyard);
            });
        }
    }
}

fn bolt_under_chandra(caster: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let (mut state, chandra) = with_chandra(caster);
    let bolt = put(&mut state, caster, "Lightning Bolt", Zone::Hand);
    pool(&mut state, caster, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(caster.opponent())]);
    priority(&mut state);
    assert_eq!(state.stack.len(), 2);
    assert_eq!(snapshot(&state.stack[1]), &state.stack[0]);
    (state, chandra, bolt)
}

fn counter_original(state: &mut GameState, caster: PlayerId, original: ObjectId) {
    remove_original(state, caster, "Counterspell", original);
    assert_eq!(state.objects.get(original).zone, Zone::Graveyard);
}

/// `caster` answers the spell `original` with Counterspell or Mindbreak Trap.
fn remove_original(state: &mut GameState, caster: PlayerId, name: &str, original: ObjectId) {
    let answer = put(state, caster, name, Zone::Hand);
    let generic = if name == "Mindbreak Trap" { 2 } else { 0 };
    pool(state, caster, &[ManaColor::U; 2], generic);
    cast(state, answer, &[Target::Object(original)]);
    // Mindbreak Trap takes any number of spells.
    if matches!(
        next(state),
        Decision::ChooseTargets {
            can_finish: true,
            ..
        }
    ) {
        act(state, Action::FinishEffectSelection);
    }
    pass_until(state, |s| s.objects.get(answer).zone == Zone::Graveyard);
    assert!(state
        .stack
        .iter()
        .all(|row| row.kind != StackItemKind::Spell || row.source != original));
}

fn check_player_redirect(name: &str, countered: bool) {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, chandra, bolt) = bolt_under_chandra(caster);
        act(&mut game, Action::Pass);
        for replace in [false, true] {
            compare_replay(game.clone(), |state, reload| {
                redirect(state, other, name, bolt, Target::Player(caster), reload);
                let [original, trigger] = state.stack.as_slice() else {
                    panic!("expected Bolt and Chandra's trigger");
                };
                assert_eq!(trigger.controller, caster);
                assert_eq!(
                    original.controller,
                    if name == "Commandeer" { other } else { caster }
                );
                assert_eq!(original.targets, [Target::Player(caster)]);
                if countered {
                    counter_original(state, caster, bolt);
                    checkpoint(state, reload);
                } else {
                    assert_eq!(snapshot(trigger), original);
                }
                copy_choice(
                    state,
                    chandra,
                    bolt,
                    StackTargetContractV4::Player(caster),
                    replace.then_some(Target::Player(other)),
                    reload,
                );
                let original_damage = if countered { 0 } else { 3 };
                assert_eq!(
                    state.players[caster.index()].life,
                    20 - original_damage - if replace { 0 } else { 3 }
                );
                assert_eq!(
                    state.players[other.index()].life,
                    if replace { 17 } else { 20 }
                );
            });
        }
    }
}

#[test]
fn misdirection_changes_a_live_player_target_before_the_copy() {
    check_player_redirect("Misdirection", false);
}

#[test]
fn countering_the_redirected_original_preserves_its_last_player_target() {
    check_player_redirect("Misdirection", true);
}

#[test]
fn commandeer_changes_the_parent_controller_but_the_caster_still_copies() {
    check_player_redirect("Commandeer", false);
    check_player_redirect("Commandeer", true);
}

#[test]
fn unchanged_target_with_or_without_a_control_change() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (game, chandra, bolt) = bolt_under_chandra(caster);
        for steal in [false, true] {
            compare_replay(game.clone(), |state, reload| {
                if steal {
                    act(state, Action::Pass);
                    redirect(
                        state,
                        other,
                        "Commandeer",
                        bolt,
                        Target::Player(other),
                        reload,
                    );
                }
                copy_choice(
                    state,
                    chandra,
                    bolt,
                    StackTargetContractV4::Player(other),
                    None,
                    reload,
                );
                assert_eq!(state.players[other.index()].life, 14);
                assert_eq!(state.players[caster.index()].life, 20);
            });
        }
    }
}

#[test]
fn only_reselecting_a_returned_creature_binds_its_new_incarnation() {
    for caster in [P0, P1] {
        let (mut game, chandra, bolt) = bolt_under_chandra(caster);
        let elves = put(&mut game, caster, "Llanowar Elves", Zone::Battlefield);
        let target = Target::Object(elves);
        let inherited = StackTargetContractV4::of_object(&game, elves);
        let blink = put(&mut game, caster, "Ephemerate", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::W], 0);
        act(&mut game, Action::Pass);
        for reselect in [false, true] {
            compare_replay(game.clone(), |state, reload| {
                redirect(
                    state,
                    caster.opponent(),
                    "Misdirection",
                    bolt,
                    target,
                    reload,
                );
                cast(state, blink, &[target]);
                pass_until(state, |s| s.objects.get(elves).zone_change_count == 2);
                assert_ne!(StackTargetContractV4::of_object(state, elves), inherited);
                copy_choice(
                    state,
                    chandra,
                    bolt,
                    inherited,
                    reselect.then_some(target),
                    reload,
                );
                assert_eq!(
                    state.objects.get(elves).zone,
                    if reselect {
                        Zone::Graveyard
                    } else {
                        Zone::Battlefield
                    }
                );
                assert_eq!(state.players.each_ref().map(|p| p.life), [20, 20]);
            });
        }
    }
}

fn refuses_copy(state: &GameState) {
    let mut state: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    for _ in 0..3 {
        match engine::advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => act(&mut state, Action::Pass),
            Decision::Halted {
                mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                ..
            } => {
                assert!(!state.stack.iter().any(|row| row.is_copy));
                return;
            }
            other => panic!("unexpected decision for unsupported copy history: {other:?}"),
        }
    }
    panic!("invalid snapshot did not halt");
}

#[test]
fn a_stale_snapshot_and_an_unsupported_control_change_are_refused() {
    for caster in [P0, P1] {
        let (mut state, _, bolt) = bolt_under_chandra(caster);
        let frozen = state.stack[1].inline_effect.clone();
        act(&mut state, Action::Pass);
        redirect(
            &mut state,
            caster.opponent(),
            "Misdirection",
            bolt,
            Target::Player(caster),
            true,
        );
        let mut stale = state.clone();
        stale.stack[1].inline_effect = frozen;
        refuses_copy(&stale);
        counter_original(&mut state, caster, bolt);
        let Some(EffectOp::CopySpellSnapshot { spell }) = &mut state.stack[0].inline_effect else {
            panic!("missing Chandra trigger");
        };
        spell.controller = caster.opponent();
        spell.v4.source_contract.as_mut().unwrap().controller = caster.opponent();
        refuses_copy(&state);
    }
}

#[test]
fn misdirection_cannot_repair_an_already_mismatched_snapshot() {
    for caster in [P0, P1] {
        let (mut state, chandra, bolt) = bolt_under_chandra(caster);
        let different = StackTargetContractV4::of_object(&state, chandra);
        let Some(EffectOp::CopySpellSnapshot { spell }) = &mut state.stack[1].inline_effect else {
            panic!("missing Chandra trigger");
        };
        spell.targets[0] = different.target();
        spell.v4.target_contracts[0] = different;
        act(&mut state, Action::Pass);
        redirect(
            &mut state,
            caster.opponent(),
            "Misdirection",
            bolt,
            Target::Player(caster),
            false,
        );
        assert_eq!(snapshot(&state.stack[1]).v4.target_contracts, [different]);
        refuses_copy(&state);
    }
}

/// The permanents that the targeting events of `spell` name, in order.
fn targeting_rows(state: &GameState, spell: StackItemId) -> Vec<Target> {
    state
        .engine
        .event_history
        .iter()
        .filter_map(|event| match event {
            event::CommittedEvent::Targeted {
                target,
                targeting_stack_item,
                ..
            } if *targeting_stack_item == spell => Some(Target::Object(*target)),
            _ => None,
        })
        .collect()
}

/// `actor` takes `original` with Commandeer and answers each target slot, if any.
fn commandeer(
    state: &mut GameState,
    actor: PlayerId,
    original: ObjectId,
    targets: &[Target],
    reload: bool,
) {
    let spell = put(state, actor, "Commandeer", Zone::Hand);
    pool(state, actor, &[ManaColor::U; 2], 5);
    cast(state, spell, &[Target::Object(original)]);
    for &target in targets {
        let prompt = settle(state);
        assert!(
            matches!(
                &prompt,
                Some(Decision::ChooseEffectTargets {
                    player,
                    source,
                    legal_targets,
                    can_finish: false,
                    ..
                }) if *player == actor && *source == spell && legal_targets.contains(&target)
            ),
            "expected a slot that can take {target:?}, got {prompt:?}"
        );
        checkpoint(state, reload);
        act(state, Action::ChooseEffectTarget(target));
    }
    pass_until(state, |s| s.objects.get(spell).zone == Zone::Graveyard);
    priority(state);
    checkpoint(state, reload);
}

/// One change of a stolen spell's two targets.
struct TwoTargets {
    name: &'static str,
    mode: Option<u8>,
    first: [Target; 2],
    last: [Target; 2],
    /// What Commandeer adds to the spell's targeting events.
    added: Vec<Target>,
    /// Whether the events show that `first` are not the last targets.
    first_refused: bool,
    /// The permanents that the copy destroys.
    destroyed: Vec<Target>,
}

#[test]
fn issue1331_a_stolen_spell_with_two_targets_copies_its_last_targets() {
    // Kolaghan's Command: discard and destroy, or destroy and deal 2 damage.
    const DISCARD_DESTROY: Option<u8> = Some(3);
    const DESTROY_DAMAGE: Option<u8> = Some(5);
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, chandra) = with_chandra(caster);
        let [x, y, z] = [(); 3]
            .map(|()| Target::Object(put(&mut game, other, "Myr Enforcer", Zone::Battlefield)));
        for player in [P0, P1] {
            put(&mut game, player, "Island", Zone::Hand);
        }
        let [me, you] = [caster, other].map(Target::Player);
        let force = |last, added, first_refused, destroyed| TwoTargets {
            name: "Force of Vigor",
            mode: None,
            first: [x, y],
            last,
            added,
            first_refused,
            destroyed,
        };
        let command = |mode, first, last, added, first_refused, destroyed| TwoTargets {
            name: "Kolaghan's Command",
            mode,
            first,
            last,
            added,
            first_refused,
            destroyed,
        };
        for case in [
            force([y, z], vec![y, z], true, vec![y, z]),
            // A kept slot is logged again with the changed one.
            force([x, z], vec![x, z], true, vec![x, z]),
            // Keeping every target logs nothing.
            force([x, y], vec![], false, vec![x, y]),
            // A player has no targeting event, so a change of that slot
            // alone leaves nothing that rules out the first targets.
            command(DISCARD_DESTROY, [you, x], [me, x], vec![x], false, vec![x]),
            command(DISCARD_DESTROY, [you, x], [you, y], vec![y], true, vec![y]),
            command(DESTROY_DAMAGE, [x, y], [x, you], vec![x], true, vec![x]),
            // Two slots with one permanent share one event.
            command(DESTROY_DAMAGE, [x, y], [z, z], vec![z], true, vec![z]),
            command(DESTROY_DAMAGE, [x, x], [x, x], vec![], false, vec![x]),
            command(DESTROY_DAMAGE, [x, x], [y, x], vec![y, x], true, vec![y]),
        ] {
            check_two_targets(&game, chandra, caster, &case);
        }
    }
}

fn check_two_targets(game: &GameState, chandra: ObjectId, caster: PlayerId, case: &TwoTargets) {
    let other = caster.opponent();
    let mut game = game.clone();
    let original = put(&mut game, caster, case.name, Zone::Hand);
    if case.mode.is_some() {
        pool(&mut game, caster, &[ManaColor::B, ManaColor::R], 1);
    } else {
        pool(&mut game, caster, &[ManaColor::G; 2], 2);
    }
    cast(&mut game, original, &[]);
    if let Some(mode) = case.mode {
        assert!(matches!(
            next(&mut game),
            Decision::ChooseSpellMode { legal_modes, .. } if legal_modes.contains(&mode)
        ));
        act(&mut game, Action::ChooseSpellMode(mode));
    }
    for target in case.first {
        choose_target(&mut game, target);
    }
    priority(&mut game);
    let [row, trigger] = game.stack.as_slice() else {
        panic!("expected {} and Chandra's trigger", case.name);
    };
    assert_eq!(snapshot(trigger), row);
    assert_eq!(row.targets, case.first);
    let id = row.v4.stack_item_id;
    let at_cast = row.v4.target_contracts.clone();
    let mut rows = targeting_rows(&game, id);
    rows.extend_from_slice(&case.added);
    act(&mut game, Action::Pass);
    compare_replay(game, |state, reload| {
        commandeer(state, other, original, &case.last, reload);
        assert_eq!(targeting_rows(state, id), rows);
        let [row, trigger] = state.stack.as_slice() else {
            panic!("expected {} and Chandra's trigger", case.name);
        };
        assert_eq!((row.controller, trigger.controller), (other, caster));
        assert_eq!(row.targets, case.last);
        assert_eq!(snapshot(trigger), row);
        let inherited = row.v4.target_contracts.clone();
        counter_original(state, caster, original);
        if case.first_refused {
            // Only the targets differ from the genuine stolen spell.
            let mut stale = state.clone();
            let Some(EffectOp::CopySpellSnapshot { spell }) = &mut stale.stack[0].inline_effect
            else {
                panic!("missing Chandra trigger");
            };
            spell.targets = case.first.to_vec();
            spell.v4.target_contracts.clone_from(&at_cast);
            refuses_copy(&stale);
        }
        for _ in case.last {
            let prompt = settle(state);
            assert!(
                matches!(
                    &prompt,
                    Some(Decision::ChooseEffectTargets {
                        player,
                        source,
                        selected_count: 0,
                        min_targets: 0,
                        max_targets: 1,
                        can_finish: true,
                        ..
                    }) if (*player, *source) == (caster, chandra)
                ),
                "expected Chandra's choice for a slot, got {prompt:?}"
            );
            let saved = snapshot(state.stack.last().unwrap());
            assert_eq!((saved.source, saved.controller), (original, other));
            assert_eq!(saved.targets, case.last);
            assert_eq!(saved.v4.target_contracts, inherited);
            checkpoint(state, reload);
            act(state, Action::FinishEffectSelection);
        }
        priority(state);
        let [copy] = state.stack.as_slice() else {
            panic!("expected only the copy");
        };
        assert!(copy.is_copy);
        assert_eq!(copy.controller, caster);
        assert_eq!(copy.targets, case.last);
        assert_eq!(copy.v4.target_contracts, inherited);
        let origin = state.objects.get(copy.source).spell_copy_origin.unwrap();
        assert_eq!((origin.parent, origin.parent_controller), (original, other));
        checkpoint(state, reload);
        settled(state);
        let destroyed: Vec<_> = state.players[other.index()]
            .graveyard
            .iter()
            .filter(|&&card| state.objects.get(card).name == "Myr Enforcer")
            .map(|&card| Target::Object(card))
            .collect();
        assert_eq!(destroyed, case.destroyed);
        for player in [P0, P1] {
            let aimed = case.last.contains(&Target::Player(player));
            let expected = match case.mode {
                Some(3) if aimed => (20, 0),
                Some(_) if aimed => (18, 1),
                _ => (20, 1),
            };
            let seat = &state.players[player.index()];
            assert_eq!((seat.life, seat.hand.len()), expected, "{player:?}");
        }
    });
}

/// Older builds kept the cast-time targets and controller in Chandra's
/// trigger. Such a save loads once the stolen spell has left the stack.
#[test]
fn issue1331_an_older_save_with_a_stolen_spell_still_loads() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, chandra, bolt) = bolt_under_chandra(caster);
        let at_cast = game.stack[1].inline_effect.clone();
        act(&mut game, Action::Pass);
        for last in [other, caster] {
            compare_replay(game.clone(), |state, reload| {
                redirect(
                    state,
                    other,
                    "Commandeer",
                    bolt,
                    Target::Player(last),
                    reload,
                );
                counter_original(state, caster, bolt);
                state.stack[0].inline_effect.clone_from(&at_cast);
                assert_eq!(snapshot(&state.stack[0]).controller, caster);
                checkpoint(state, reload);
                copy_choice(
                    state,
                    chandra,
                    bolt,
                    StackTargetContractV4::Player(other),
                    None,
                    reload,
                );
                assert_eq!(state.players[other.index()].life, 17);
                assert_eq!(state.players[caster.index()].life, 20);
            });
        }
    }
}

/// A prepared spell is a copy of a card, cast from exile. It ceases to exist
/// as it leaves the stack, so no zone change shows that it left.
#[test]
fn issue1331_a_stolen_prepared_spell_is_copied_after_it_ceased() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, chandra) = with_chandra(caster);
        let emeritus = put(&mut game, caster, "Emeritus of Ideation", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::U; 2], 3);
        cast(&mut game, emeritus, &[]);
        settled(&mut game);
        let recall = *game
            .exile
            .last()
            .expect("the prepared spell waits in exile");
        assert_eq!(
            game.objects.get(recall).card_def,
            card_id_by_name("Ancestral Recall").unwrap()
        );
        pool(&mut game, caster, &[ManaColor::U], 0);
        cast(&mut game, recall, &[Target::Player(caster)]);
        priority(&mut game);
        let [row, trigger] = game.stack.as_slice() else {
            panic!("expected Recall and Chandra's trigger");
        };
        assert_eq!((row.source, row.is_copy), (recall, false));
        assert_eq!(snapshot(trigger), row);
        let generation = game.objects.get(recall).zone_change_count;
        let libraries = game.players.each_ref().map(|player| player.library.len());
        act(&mut game, Action::Pass);
        for last in [caster, other] {
            for answer in [None, Some("Counterspell"), Some("Mindbreak Trap")] {
                compare_replay(game.clone(), |state, reload| {
                    redirect(
                        state,
                        other,
                        "Commandeer",
                        recall,
                        Target::Player(last),
                        reload,
                    );
                    let [row, trigger] = state.stack.as_slice() else {
                        panic!("expected Recall and Chandra's trigger");
                    };
                    assert_eq!((row.controller, trigger.controller), (other, caster));
                    assert_eq!(snapshot(trigger), row);
                    if let Some(answer) = answer {
                        remove_original(state, caster, answer, recall);
                        let ceased = state.objects.get(recall);
                        assert_eq!(
                            (ceased.zone, ceased.zone_change_count),
                            (Zone::Stack, generation)
                        );
                        refuses_copy(&without_prepare_departure(state));
                        checkpoint(state, reload);
                    }
                    copy_choice(
                        state,
                        chandra,
                        recall,
                        StackTargetContractV4::Player(last),
                        None,
                        reload,
                    );
                    let spells = if answer.is_none() { 2 } else { 1 };
                    for player in [P0, P1] {
                        let drawn = if player == last { 3 * spells } else { 0 };
                        assert_eq!(
                            state.players[player.index()].library.len(),
                            libraries[player.index()] - drawn,
                            "{player:?} after {answer:?}"
                        );
                    }
                });
            }
        }
    }
}

/// `state` without the one record that its prepared spell ceased to exist.
fn without_prepare_departure(state: &GameState) -> GameState {
    let mut saved = serde_json::to_value(state).unwrap();
    let history = saved["engine"]["event_history"].as_array_mut().unwrap();
    let events = history.len();
    history.retain(|event| event.get("PrepareCopyCeasedV1").is_none());
    assert_eq!(history.len() + 1, events);
    serde_json::from_value(saved).unwrap()
}

#[test]
fn issue1331_a_stolen_counterspell_is_copied_with_its_last_spell_target() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, chandra) = with_chandra(caster);
        let recall = put(&mut game, other, "Ancestral Recall", Zone::Hand);
        pool(&mut game, other, &[ManaColor::U], 0);
        act(&mut game, Action::Pass);
        cast(&mut game, recall, &[Target::Player(other)]);
        act(&mut game, Action::Pass);
        let counter = put(&mut game, caster, "Counterspell", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::U; 2], 0);
        cast(&mut game, counter, &[Target::Object(recall)]);
        priority(&mut game);
        let at_cast = game.stack[1].v4.target_contracts.clone();
        let id = game.stack[1].v4.stack_item_id;
        let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Player(other)]);
        priority(&mut game);
        let inherited = StackTargetContractV4::of_object(&game, bolt);
        let library = game.players[other.index()].library.len();
        act(&mut game, Action::Pass);
        for (countered, replace) in [(false, false), (false, true), (true, false), (true, true)] {
            compare_replay(game.clone(), |state, reload| {
                redirect(
                    state,
                    other,
                    "Commandeer",
                    counter,
                    Target::Object(bolt),
                    reload,
                );
                assert_eq!(state.stack[1].controller, other);
                assert_eq!(
                    targeting_rows(state, id),
                    [recall, bolt].map(Target::Object)
                );
                pass_until(state, |s| s.objects.get(bolt).zone == Zone::Graveyard);
                if countered {
                    counter_original(state, caster, counter);
                    // The records show that Recall is not its last target.
                    let mut stale = state.clone();
                    let Some(EffectOp::CopySpellSnapshot { spell }) =
                        &mut stale.stack.last_mut().unwrap().inline_effect
                    else {
                        panic!("missing Chandra trigger");
                    };
                    spell.targets = vec![Target::Object(recall)];
                    spell.v4.target_contracts.clone_from(&at_cast);
                    refuses_copy(&stale);
                    checkpoint(state, reload);
                }
                copy_choice(
                    state,
                    chandra,
                    counter,
                    inherited,
                    replace.then_some(Target::Object(recall)),
                    reload,
                );
                assert_eq!(
                    state.players[other.index()].library.len(),
                    library - if replace { 0 } else { 3 }
                );
                assert_eq!(state.players[other.index()].life, 17);
            });
        }
    }
}

#[test]
fn issue1331_a_stolen_spell_turned_from_a_creature_to_a_player_is_copied() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, chandra) = with_chandra(caster);
        let elves = put(&mut game, other, "Llanowar Elves", Zone::Battlefield);
        let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Object(elves)]);
        priority(&mut game);
        let id = game.stack[0].v4.stack_item_id;
        act(&mut game, Action::Pass);
        for (countered, replace) in [(false, false), (false, true), (true, false), (true, true)] {
            compare_replay(game.clone(), |state, reload| {
                redirect(
                    state,
                    other,
                    "Commandeer",
                    bolt,
                    Target::Player(caster),
                    reload,
                );
                // No record names a player, so the last one is the creature's.
                assert_eq!(targeting_rows(state, id), [Target::Object(elves)]);
                if countered {
                    counter_original(state, caster, bolt);
                    checkpoint(state, reload);
                }
                copy_choice(
                    state,
                    chandra,
                    bolt,
                    StackTargetContractV4::Player(caster),
                    replace.then_some(Target::Object(elves)),
                    reload,
                );
                let hits = i32::from(!countered) + i32::from(!replace);
                assert_eq!(state.players[caster.index()].life, 20 - 3 * hits);
                assert_eq!(state.players[other.index()].life, 20);
                assert_eq!(
                    state.objects.get(elves).zone,
                    if replace {
                        Zone::Graveyard
                    } else {
                        Zone::Battlefield
                    }
                );
            });
        }
    }
}

#[test]
fn issue1331_a_spell_that_changes_hands_again_is_copied_as_it_last_was() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (game, chandra, bolt) = bolt_under_chandra(caster);
        // The caster takes the spell back, and then loses it again.
        for changes in [2, 3] {
            for countered in [false, true] {
                compare_replay(game.clone(), |state, reload| {
                    let mut holder = caster;
                    for _ in 0..changes {
                        holder = holder.opponent();
                        // The active player has priority after each change.
                        if holder == other {
                            act(state, Action::Pass);
                        }
                        redirect(
                            state,
                            holder,
                            "Commandeer",
                            bolt,
                            Target::Player(holder.opponent()),
                            reload,
                        );
                        let [row, trigger] = state.stack.as_slice() else {
                            panic!("expected Bolt and Chandra's trigger");
                        };
                        assert_eq!((row.controller, trigger.controller), (holder, caster));
                        assert_eq!(snapshot(trigger), row);
                    }
                    let last = holder.opponent();
                    if countered {
                        counter_original(state, caster, bolt);
                        checkpoint(state, reload);
                    }
                    copy_choice(
                        state,
                        chandra,
                        bolt,
                        StackTargetContractV4::Player(last),
                        None,
                        reload,
                    );
                    let damage = if countered { 3 } else { 6 };
                    assert_eq!(state.players[last.index()].life, 20 - damage);
                    assert_eq!(state.players[holder.index()].life, 20);
                });
            }
        }
    }
}

#[test]
fn issue1331_a_stolen_spell_without_targets_is_copied() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, _) = with_chandra(caster);
        let ritual = put(&mut game, caster, "Dark Ritual", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::B], 0);
        cast(&mut game, ritual, &[]);
        priority(&mut game);
        assert_eq!(snapshot(&game.stack[1]), &game.stack[0]);
        act(&mut game, Action::Pass);
        for countered in [false, true] {
            compare_replay(game.clone(), |state, reload| {
                commandeer(state, other, ritual, &[], reload);
                let [row, trigger] = state.stack.as_slice() else {
                    panic!("expected Dark Ritual and Chandra's trigger");
                };
                assert_eq!((row.controller, trigger.controller), (other, caster));
                assert_eq!(snapshot(trigger), row);
                if countered {
                    counter_original(state, caster, ritual);
                    checkpoint(state, reload);
                }
                pass_until(state, |s| s.stack.last().is_some_and(|row| row.is_copy));
                let copy = state.stack.last().unwrap();
                assert_eq!(copy.controller, caster);
                assert!(copy.targets.is_empty());
                let origin = state.objects.get(copy.source).spell_copy_origin.unwrap();
                assert_eq!((origin.parent, origin.parent_controller), (ritual, other));
                checkpoint(state, reload);
                settled(state);
                assert_eq!(mana(state, caster, ManaColor::B), 3);
                assert_eq!(
                    mana(state, other, ManaColor::B),
                    if countered { 0 } else { 3 }
                );
            });
        }
    }
}

/// What each player knows of each hand.
fn hand_knowledge(state: &GameState) -> [[Vec<ObjectId>; 2]; 2] {
    [P0, P1].map(|observer| {
        [P0, P1].map(|owner| {
            state
                .known_hand_cards(observer, owner)
                .iter()
                .map(|entry| entry.object)
                .collect()
        })
    })
}

/// Chandra's trigger resolves above `original`, whose payment the copy keeps.
fn resolve_copy_trigger(state: &mut GameState, original: ObjectId, reload: bool) {
    let [row, trigger] = state.stack.as_slice() else {
        panic!("expected the original and Chandra's trigger");
    };
    assert_eq!(row.source, original);
    assert_eq!(snapshot(trigger), row);
    let row = row.clone();
    assert_eq!(row.v4.paid_cost_refs.len(), 1);
    checkpoint(state, reload);
    if row.targets.is_empty() {
        pass_until(state, |s| s.stack.last().is_some_and(|item| item.is_copy));
    } else {
        assert!(matches!(
            settle(state),
            Some(Decision::ChooseEffectTargets {
                can_finish: true,
                ..
            })
        ));
        checkpoint(state, reload);
        act(state, Action::FinishEffectSelection);
        priority(state);
    }
    let [parent, copy] = state.stack.as_slice() else {
        panic!("expected the original and its copy");
    };
    assert_eq!(parent, &row);
    assert!(copy.is_copy);
    assert_eq!(copy.targets, row.targets);
    assert_eq!(copy.v4.paid_cost_refs, row.v4.paid_cost_refs);
    assert_eq!(copy.discarded, row.discarded);
    checkpoint(state, reload);
}

#[test]
fn issue1699_a_copy_of_monstrous_emergence_uses_the_creature_of_the_original() {
    for caster in [P0, P1] {
        for zone in [Zone::Battlefield, Zone::Hand] {
            let other = caster.opponent();
            let (mut game, _) = with_chandra(caster);
            let [enforcer, cat] =
                ["Myr Enforcer", "Sacred Cat"].map(|name| put(&mut game, caster, name, zone));
            let victim = put(&mut game, other, "Tinder Wall", Zone::Battlefield);
            game.objects.get_mut(victim).counters.plus1_plus1 = 20;
            let emergence = put(&mut game, caster, "Monstrous Emergence", Zone::Hand);
            pool(&mut game, caster, &[ManaColor::G], 1);
            cast(&mut game, emergence, &[Target::Object(victim)]);
            let prompt = next(&mut game);
            assert!(
                matches!(
                    &prompt,
                    Decision::ChooseCostTargets {
                        player,
                        source,
                        cost_kind: engine::CostKind::ChooseCreatureOrRevealCreature,
                        candidates,
                        ..
                    } if (*player, *source) == (caster, emergence)
                        && candidates.as_slice() == [enforcer, cat]
                ),
                "expected the choice of a creature, got {prompt:?}"
            );
            act(&mut game, Action::ChooseCostTarget(enforcer));
            priority(&mut game);
            assert_eq!(
                game.stack[0].v4.paid_cost_refs[0].object, enforcer,
                "the original's chosen creature"
            );
            let known = hand_knowledge(&game);
            let mut revealed = Vec::new();
            if zone == Zone::Hand {
                revealed.push(enforcer);
            }
            assert_eq!(known[other.index()][caster.index()], revealed);
            compare_replay(game, |state, reload| {
                resolve_copy_trigger(state, emergence, reload);
                assert_eq!(state.objects.get(victim).damage, 0);
                pass_until(state, |s| s.stack.len() == 1);
                assert_eq!(state.objects.get(victim).damage, 4, "the copy");
                assert_eq!(state.stack[0].source, emergence);
                assert_eq!(hand_knowledge(state), known);
                checkpoint(state, reload);
                settled(state);
                assert_eq!(state.objects.get(victim).damage, 8, "both spells");
                assert_eq!(state.objects.get(emergence).zone, Zone::Graveyard);
                assert_eq!(state.objects.get(enforcer).zone, zone);
                assert_eq!(hand_knowledge(state), known);
            });
        }
    }
}

#[test]
fn issue1699_monstrous_emergence_and_its_copy_use_an_animated_lands_power() {
    for caster in [P0, P1] {
        let (mut game, _) = with_chandra(caster);
        let factory = put(&mut game, caster, "Mishra's Factory", Zone::Battlefield);
        pool(&mut game, caster, &[], 1);
        activate(&mut game, factory, 0, &[]);
        settled(&mut game);
        put(&mut game, caster, "Sacred Cat", Zone::Battlefield);
        let victim = put(
            &mut game,
            caster.opponent(),
            "Myr Enforcer",
            Zone::Battlefield,
        );
        let emergence = put(&mut game, caster, "Monstrous Emergence", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::G], 1);
        cast(&mut game, emergence, &[Target::Object(victim)]);
        assert!(
            matches!(next(&mut game), Decision::ChooseCostTargets { candidates, .. }
            if candidates.contains(&factory))
        );
        act(&mut game, Action::ChooseCostTarget(factory));
        priority(&mut game);
        assert_eq!(game.stack[0].v4.paid_cost_refs[0].object, factory);
        compare_replay(game, |state, reload| {
            resolve_copy_trigger(state, emergence, reload);
            pass_until(state, |s| s.stack.len() == 1);
            assert_eq!(state.objects.get(victim).damage, 2, "the copy");
            checkpoint(state, reload);
            settled(state);
            assert_eq!(state.objects.get(victim).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(emergence).zone, Zone::Graveyard);
        });
    }
}

#[test]
fn issue1699_a_copy_of_grab_the_prize_uses_the_card_discarded_for_the_original() {
    for caster in [P0, P1] {
        for (name, damage) in [("Lightning Bolt", 2), ("Mountain", 0)] {
            let other = caster.opponent();
            let (mut game, _) = with_chandra(caster);
            let discard = put(&mut game, caster, name, Zone::Hand);
            let kept = put(&mut game, caster, "Island", Zone::Hand);
            let grab = put(&mut game, caster, "Grab the Prize", Zone::Hand);
            pool(&mut game, caster, &[ManaColor::R], 1);
            cast(&mut game, grab, &[]);
            let prompt = next(&mut game);
            assert!(
                matches!(
                    &prompt,
                    Decision::Discard { player, count: 1, choices }
                        if *player == caster && choices.contains(&discard) && choices.contains(&kept)
                ),
                "expected the discard, got {prompt:?}"
            );
            act(&mut game, Action::Discard(vec![discard]));
            priority(&mut game);
            assert_eq!(game.stack[0].discarded, [discard]);
            compare_replay(game, |state, reload| {
                resolve_copy_trigger(state, grab, reload);
                assert_eq!(state.players[caster.index()].hand, [kept]);
                pass_until(state, |s| s.stack.len() == 1);
                assert_eq!(state.stack[0].source, grab);
                assert_eq!(state.players[caster.index()].hand.len(), 3, "the copy drew");
                assert_eq!(state.players[other.index()].life, 20 - damage, "the copy");
                checkpoint(state, reload);
                settled(state);
                assert_eq!(state.players[caster.index()].hand.len(), 5, "both drew");
                assert_eq!(
                    state.players[other.index()].life,
                    20 - 2 * damage,
                    "both spells"
                );
                assert_eq!(state.players[caster.index()].life, 20);
                assert_eq!(state.objects.get(discard).zone, Zone::Graveyard);
            });
        }
    }
}

// ---- The spell's own casualty and replicate triggers (#1694) -------------------

/// The spell that each copy of a casualty or replicate trigger copies.
fn own_snapshots(trigger: &StackItem) -> Vec<&StackItem> {
    let ops = match trigger.inline_effect.as_ref() {
        Some(EffectOp::Sequence(ops)) => ops.as_slice(),
        Some(op) => std::slice::from_ref(op),
        None => panic!("expected a copy trigger"),
    };
    ops.iter()
        .map(|op| match op {
            EffectOp::CopySpellSnapshot { spell } => spell.as_ref(),
            other => panic!("expected a copy of a spell, got {other:?}"),
        })
        .collect()
}

/// Casts `spell` at `target` and pays its casualty or replicate, `option` times.
fn cast_for_copies(state: &mut GameState, spell: ObjectId, target: Target, option: u16) {
    assert!(castable(state, spell));
    act(state, Action::CastSpell(spell));
    for _ in 0..5 {
        let action = match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target));
                Action::ChooseTarget(target)
            }
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(option),
            Decision::ChooseCostTargets { candidates, .. } => {
                Action::ChooseCostTarget(candidates[0])
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected choice: {other:?}"),
        };
        act(state, action);
    }
    priority(state);
    let trigger = state.stack.last().unwrap();
    assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
    assert_eq!(trigger.source, spell);
}

/// `actor` changes `original` with Misdirection or Commandeer. Its waiting
/// trigger stays with the caster and names the spell as it is now.
fn changed_under_its_trigger(
    state: &mut GameState,
    actor: PlayerId,
    name: &str,
    original: ObjectId,
    new_target: Target,
    reload: bool,
) {
    let caster = actor.opponent();
    act(state, Action::Pass);
    redirect(state, actor, name, original, new_target, reload);
    let [.., row, trigger] = state.stack.as_slice() else {
        panic!("expected the spell and its trigger");
    };
    assert_eq!(row.source, original);
    assert_eq!(row.targets, [new_target]);
    let holder = if name == "Commandeer" { actor } else { caster };
    assert_eq!((row.controller, trigger.controller), (holder, caster));
    assert!(own_snapshots(trigger).iter().all(|copied| *copied == row));
}

/// Answers the caster's choice for the next copy: a new target, or the old one.
fn answer_copy(
    state: &mut GameState,
    caster: PlayerId,
    original: ObjectId,
    replacement: Option<Target>,
    reload: bool,
) {
    let prompt = settle(state).expect("the copy may get a new target");
    let Decision::ChooseEffectTargets {
        player,
        source,
        can_finish: true,
        legal_targets,
        ..
    } = prompt
    else {
        panic!("unexpected copy prompt {prompt:?}");
    };
    assert_eq!((player, source), (caster, original));
    checkpoint(state, reload);
    act(
        state,
        replacement.map_or(Action::FinishEffectSelection, |target| {
            assert!(legal_targets.contains(&target));
            Action::ChooseEffectTarget(target)
        }),
    );
}

/// The copies on the stack belong to `caster` and have these targets.
fn copies_are(state: &GameState, caster: PlayerId, original: ObjectId, targets: &[Target]) {
    let copies: Vec<_> = state.stack.iter().filter(|row| row.is_copy).collect();
    assert_eq!(copies.len(), targets.len());
    for (copy, target) in copies.into_iter().zip(targets) {
        assert_eq!(copy.controller, caster);
        assert_eq!(copy.targets, [*target]);
        let origin = state.objects.get(copy.source).spell_copy_origin.unwrap();
        assert_eq!(origin.parent, original);
    }
}

/// Whether a changed save stops before the waiting trigger offers a choice.
fn stops(state: &GameState) -> bool {
    let mut state: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    for _ in 0..3 {
        match engine::advance_until_decision(&mut state) {
            Decision::Halted { .. } => return true,
            Decision::CastSpellOrPass { .. } => {}
            _ => return false,
        }
        if engine::step(&mut state, Action::Pass).is_err() {
            return true;
        }
    }
    false
}

/// `caster` has cast Gigadrowse at the first of the opponent's three Myr
/// Enforcers and paid for replicate twice.
fn waiting_replicate(caster: PlayerId) -> (GameState, ObjectId, [ObjectId; 3]) {
    let mut state = first_main(caster);
    let enforcers = [(); 3].map(|()| {
        put(
            &mut state,
            caster.opponent(),
            "Myr Enforcer",
            Zone::Battlefield,
        )
    });
    let drowse = put(&mut state, caster, "Gigadrowse", Zone::Hand);
    pool(&mut state, caster, &[ManaColor::U; 3], 0);
    cast_for_copies(&mut state, drowse, Target::Object(enforcers[0]), 2);
    let [row, trigger] = state.stack.as_slice() else {
        panic!("expected Gigadrowse and its replicate trigger");
    };
    assert_eq!(own_snapshots(trigger), [row, row]);
    (state, drowse, enforcers)
}

#[test]
fn issue1694_replicate_copies_a_changed_spell_as_it_last_was() {
    for caster in [P0, P1] {
        let (game, drowse, enforcers) = waiting_replicate(caster);
        let [_, y, z] = enforcers.map(Target::Object);
        for name in ["Misdirection", "Commandeer"] {
            for countered in [false, true] {
                compare_replay(game.clone(), |state, reload| {
                    changed_under_its_trigger(state, caster.opponent(), name, drowse, y, reload);
                    if countered {
                        counter_original(state, caster, drowse);
                        checkpoint(state, reload);
                    }
                    answer_copy(state, caster, drowse, None, reload);
                    answer_copy(state, caster, drowse, Some(z), reload);
                    priority(state);
                    copies_are(state, caster, drowse, &[y, z]);
                    checkpoint(state, reload);
                    settled(state);
                    assert_eq!(state.objects.get(drowse).zone, Zone::Graveyard);
                    let tapped = enforcers.map(|enforcer| state.objects.get(enforcer).tapped);
                    assert_eq!(tapped, [false, true, true], "{name}, {countered}");
                });
            }
        }
    }
}

/// Misdirection changes a spell above, and the replicate trigger stays as it is.
#[test]
fn issue1694_replicate_ignores_a_change_of_another_spell() {
    for caster in [P0, P1] {
        let (mut game, drowse, enforcers) = waiting_replicate(caster);
        let [x, _, z] = enforcers.map(Target::Object);
        let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Player(caster.opponent())]);
        priority(&mut game);
        act(&mut game, Action::Pass);
        compare_replay(game, |state, reload| {
            let trigger = state.stack[1].clone();
            let last = Target::Player(caster);
            redirect(state, caster.opponent(), "Misdirection", bolt, last, reload);
            assert_eq!(state.stack[1], trigger);
            answer_copy(state, caster, drowse, None, reload);
            answer_copy(state, caster, drowse, Some(z), reload);
            priority(state);
            copies_are(state, caster, drowse, &[x, z]);
            settled(state);
            let tapped = enforcers.map(|enforcer| state.objects.get(enforcer).tapped);
            assert_eq!(tapped, [true, false, true]);
            assert_eq!(state.players[caster.index()].life, 17);
        });
    }
}

#[test]
fn issue1694_casualty_copies_a_changed_spell_for_its_caster() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let mut game = first_main(caster);
        put(&mut game, caster, "Llanowar Elves", Zone::Battlefield);
        let [first, second] = [(); 2].map(|()| {
            let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
            pool(&mut game, caster, &[ManaColor::R], 0);
            cast(&mut game, bolt, &[Target::Player(other)]);
            priority(&mut game);
            Target::Object(bolt)
        });
        let vanish = put(&mut game, caster, "Make Disappear", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::U], 1);
        cast_for_copies(&mut game, vanish, first, 1);
        assert_eq!(own_snapshots(&game.stack[3]), [&game.stack[2]]);
        for name in ["Misdirection", "Commandeer"] {
            for (countered, replace) in [(false, false), (false, true), (true, false), (true, true)]
            {
                compare_replay(game.clone(), |state, reload| {
                    changed_under_its_trigger(state, other, name, vanish, second, reload);
                    if countered {
                        counter_original(state, caster, vanish);
                        checkpoint(state, reload);
                    }
                    answer_copy(state, caster, vanish, replace.then_some(first), reload);
                    priority(state);
                    copies_are(
                        state,
                        caster,
                        vanish,
                        &[if replace { first } else { second }],
                    );
                    checkpoint(state, reload);
                    // Nobody pays for the Bolts.
                    while let Some(decision) = settle(state) {
                        assert!(
                            matches!(decision, Decision::ChooseEffectBoolean { .. }),
                            "{decision:?}"
                        );
                        act(state, Action::ChooseEffectBoolean(false));
                    }
                    assert_eq!(state.objects.get(vanish).zone, Zone::Graveyard);
                    let bolts = if replace && !countered { 0 } else { 1 };
                    assert_eq!(state.players[other.index()].life, 20 - 3 * bolts);
                });
            }
        }
    }
}

/// Consign to Memory can be turned to its own replicate trigger, which has left
/// the stack when the copy is made. The copy can still counter the first target.
#[test]
fn issue1694_consign_to_memory_turned_to_its_own_trigger_is_copied() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let mut game = first_main(other);
        let inspector = put(&mut game, other, "Thraben Inspector", Zone::Hand);
        pool(&mut game, other, &[ManaColor::W], 0);
        cast(&mut game, inspector, &[]);
        pass_until(&mut game, |state| {
            state.objects.get(inspector).zone == Zone::Battlefield && !state.stack.is_empty()
        });
        let [investigate] = game.stack.as_slice() else {
            panic!("expected only the Inspector's trigger");
        };
        let investigate = Target::StackItem(investigate.v4.stack_item_id);
        act(&mut game, Action::Pass);
        let consign = put(&mut game, caster, "Consign to Memory", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::U], 1);
        cast_for_copies(&mut game, consign, investigate, 1);
        let own = Target::StackItem(game.stack[2].v4.stack_item_id);
        for name in ["Misdirection", "Commandeer"] {
            for replace in [false, true] {
                compare_replay(game.clone(), |state, reload| {
                    changed_under_its_trigger(state, other, name, consign, own, reload);
                    let replacement = replace.then_some(investigate);
                    answer_copy(state, caster, consign, replacement, reload);
                    priority(state);
                    copies_are(state, caster, consign, &[replacement.unwrap_or(own)]);
                    checkpoint(state, reload);
                    settled(state);
                    assert_eq!(state.objects.get(consign).zone, Zone::Graveyard);
                    // The countered trigger makes no Clue.
                    let permanents = state.players[other.index()].battlefield.len();
                    assert_eq!(permanents, if replace { 1 } else { 2 }, "{name}");
                });
            }
        }
    }
}

#[test]
fn issue1694_changed_saves_with_a_waiting_replicate_are_refused() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (game, drowse, enforcers) = waiting_replicate(caster);
        let [x, y, _] = enforcers.map(Target::Object);
        let at_cast = game.stack[1].inline_effect.clone();
        assert!(!stops(&game));
        // The trigger still belongs to the player who cast the spell.
        let given_away = |state: &GameState| {
            let mut state = state.clone();
            let trigger = state.stack.last_mut().unwrap();
            trigger.controller = other;
            trigger.v4.source_contract.as_mut().unwrap().controller = other;
            state
        };
        for name in ["Misdirection", "Commandeer"] {
            let mut state = game.clone();
            changed_under_its_trigger(&mut state, other, name, drowse, y, false);
            assert!(!stops(&state), "{name}");
            let mut stale = state.clone();
            stale.stack[1].inline_effect.clone_from(&at_cast);
            assert!(stops(&stale), "{name}, the spell from the cast");
            assert!(stops(&given_away(&state)), "{name}, another player");

            counter_original(&mut state, caster, drowse);
            priority(&mut state);
            assert!(!stops(&state), "{name}, countered");
            assert!(
                stops(&given_away(&state)),
                "{name}, countered, another player"
            );
            // An older version kept the spell from the cast. Such a save still
            // loads once the spell has left, and copies the first target.
            let mut old = state.clone();
            old.stack[0].inline_effect.clone_from(&at_cast);
            answer_copy(&mut old, caster, drowse, None, true);
            answer_copy(&mut old, caster, drowse, None, true);
            priority(&mut old);
            copies_are(&old, caster, drowse, &[x, x]);
            settled(&mut old);
            let tapped = enforcers.map(|enforcer| old.objects.get(enforcer).tapped);
            assert_eq!(tapped, [true, false, false]);
        }
    }
}
