//! A waiting Chandra copies the spell as it was most recently on the stack.
use super::*;
use mtg_kernel::effect::EffectOp;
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

fn compare_replay(mut live: GameState, play: impl Fn(&mut GameState, bool)) {
    let mut replay = live.clone();
    play(&mut live, false);
    play(&mut replay, true);
    assert_eq!(live.state_hash(), replay.state_hash());
    assert_eq!(live, replay);
}

fn checkpoint(state: &mut GameState, reload: bool) {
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
                    // The cast-time contract is well formed and Recall is
                    // still legal. The last targeting event rules it out.
                    let mut stale = state.clone();
                    stale.stack.last_mut().unwrap().inline_effect = frozen.clone();
                    refuses_copy(&stale);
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
    let answer = put(state, caster, "Counterspell", Zone::Hand);
    pool(state, caster, &[ManaColor::U; 2], 0);
    cast(state, answer, &[Target::Object(original)]);
    pass_until(state, |s| s.objects.get(answer).zone == Zone::Graveyard);
    assert_eq!(state.objects.get(original).zone, Zone::Graveyard);
    assert!(state.stack.iter().all(|row| row.source != original));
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
