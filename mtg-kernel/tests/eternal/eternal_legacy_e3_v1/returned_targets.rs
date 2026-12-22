//! Misdirection and Commandeer after a target has left play (#1399). A
//! permanent that left and came back is a new object (CR 400.7), even though
//! it keeps its object id here.
use super::chandra_copy::{checkpoint, compare_replay, snapshot, with_chandra};
use super::*;
use mtg_kernel::state::{StackItem, StackTargetContractV4};
use serde_json::{json, Map, Value};

const SPELLS: [&str; 2] = ["Misdirection", "Commandeer"];

fn row(state: &GameState, source: ObjectId) -> &StackItem {
    state
        .stack
        .iter()
        .find(|row| row.source == source)
        .expect("the spell is on the stack")
}

/// The object incarnations that the targeting events of `spell` name.
fn recorded(state: &GameState, spell: ObjectId) -> Vec<(ObjectId, u32)> {
    let id = row(state, spell).v4.stack_item_id;
    state
        .engine
        .event_history
        .iter()
        .filter_map(|event| match event {
            event::CommittedEvent::Targeted {
                target,
                target_zone_change_count,
                targeting_stack_item,
                ..
            } if *targeting_stack_item == id => Some((*target, *target_zone_change_count)),
            _ => None,
        })
        .collect()
}

fn lives(state: &GameState) -> [i32; 2] {
    state.players.each_ref().map(|player| player.life)
}

/// `caster` casts `name` at the other player's Llanowar Elves, the only
/// creature, and keeps priority.
fn aim_at_elves(state: &mut GameState, caster: PlayerId, name: &str) -> (ObjectId, ObjectId) {
    let elves = put(
        state,
        caster.opponent(),
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let spell = put(state, caster, name, Zone::Hand);
    pool(state, caster, &[ManaColor::R, ManaColor::W], 0);
    cast(state, spell, &[Target::Object(elves)]);
    priority(state);
    (spell, elves)
}

/// The other player passes to the creature's controller, whose Ephemerate
/// exiles and returns it. The active player has priority again.
fn blink(state: &mut GameState, creature: ObjectId) {
    let player = state.objects.get(creature).controller;
    let before = state.objects.get(creature).zone_change_count;
    act(state, Action::Pass);
    let ephemerate = put(state, player, "Ephemerate", Zone::Hand);
    pool(state, player, &[ManaColor::W], 0);
    cast(state, ephemerate, &[Target::Object(creature)]);
    pass_until(state, |state| {
        state.objects.get(creature).zone_change_count == before + 2
    });
    assert_eq!(state.objects.get(creature).zone, Zone::Battlefield);
}

/// Gives `actor`, one of the two players, priority from the active player.
fn give_priority(state: &mut GameState, actor: PlayerId) {
    if state.active_player != actor {
        act(state, Action::Pass);
    }
}

/// Resolves `actor`'s `name` on `original`. Returns its first target menu and
/// whether `actor` may finish instead, or `None` if it asks for no target.
pub(super) fn menu(
    state: &mut GameState,
    actor: PlayerId,
    name: &str,
    original: ObjectId,
) -> Option<(Vec<Target>, bool)> {
    let spell = put(state, actor, name, Zone::Hand);
    pool(
        state,
        actor,
        &[ManaColor::U; 2],
        if name == "Commandeer" { 5 } else { 3 },
    );
    cast(state, spell, &[Target::Object(original)]);
    pass_until(state, |state| {
        // `pass_until` calls this with the next decision already reached.
        match engine::advance_until_decision(&mut state.clone()) {
            Decision::ChooseEffectTargets { .. } => true,
            _ => state.objects.get(spell).zone != Zone::Stack,
        }
    });
    match next(state) {
        Decision::ChooseEffectTargets {
            player,
            source,
            legal_targets,
            can_finish,
            ..
        } => {
            assert_eq!((player, source), (actor, spell));
            Some((legal_targets, can_finish))
        }
        _ => None,
    }
}

/// Gives the last target prompt `answer`, or finishes it without one.
fn answer(state: &mut GameState, answer: Option<Target>, reload: bool) {
    checkpoint(state, reload);
    act(
        state,
        answer.map_or(Action::FinishEffectSelection, Action::ChooseEffectTarget),
    );
}

/// The returned Elves are a new target for both cards. Only Commandeer lets the
/// player keep the old one, by finishing without a choice.
#[test]
fn issue1399_a_returned_creature_can_be_chosen_as_the_new_target() {
    for caster in [P0, P1] {
        let mut game = first_main(caster);
        let (bolt, elves) = aim_at_elves(&mut game, caster, "Lightning Bolt");
        blink(&mut game, elves);
        for (name, choice) in [
            ("Misdirection", Some(Target::Object(elves))),
            ("Commandeer", Some(Target::Object(elves))),
            ("Commandeer", None),
        ] {
            for actor in [caster, caster.opponent()] {
                let mut game = game.clone();
                give_priority(&mut game, actor);
                let old = row(&game, bolt).v4.target_contracts.clone();
                assert_eq!(recorded(&game, bolt), [(elves, 0)]);
                compare_replay(game, |state, reload| {
                    let (offered, can_finish) =
                        menu(state, actor, name, bolt).expect("a target menu");
                    assert!(offered.contains(&Target::Object(elves)));
                    assert_eq!(can_finish, name == "Commandeer");
                    answer(state, choice, reload);
                    priority(state);
                    checkpoint(state, reload);
                    let live = StackTargetContractV4::of_object(state, elves);
                    assert_ne!(old, [live]);
                    let bolt_row = row(state, bolt);
                    assert_eq!(bolt_row.targets, [Target::Object(elves)]);
                    if choice.is_some() {
                        assert_eq!(bolt_row.v4.target_contracts, [live]);
                        assert_eq!(recorded(state, bolt), [(elves, 0), (elves, 2)]);
                    } else {
                        assert_eq!(bolt_row.v4.target_contracts, old);
                        assert_eq!(recorded(state, bolt), [(elves, 0)]);
                    }
                    settled(state);
                    assert_eq!(
                        state.objects.get(elves).zone,
                        if choice.is_some() {
                            Zone::Graveyard
                        } else {
                            Zone::Battlefield
                        }
                    );
                    assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
                    assert_eq!(lives(state), [20, 20]);
                });
            }
        }
        // Nothing changes the target: Bolt misses the returned creature.
        compare_replay(game, |state, reload| {
            checkpoint(state, reload);
            settled(state);
            assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(elves).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(elves).damage, 0);
            assert_eq!(lives(state), [20, 20]);
        });
    }
}

/// Misdirection has to pick another target. Commandeer may keep the target,
/// and then nothing is recorded. A new controller doesn't make the creature a
/// new object.
#[test]
fn issue1399_an_unchanged_target_is_still_the_same_target() {
    for caster in [P0, P1] {
        let mut game = first_main(caster);
        let (bolt, elves) = aim_at_elves(&mut game, caster, "Lightning Bolt");
        let mut stolen = game.clone();
        let dominate = put(&mut stolen, caster, "Dominate", Zone::Hand);
        pool(&mut stolen, caster, &[ManaColor::U; 2], 2);
        cast(&mut stolen, dominate, &[Target::Object(elves)]);
        if let Decision::ChooseEffectOption { source, .. } = next(&mut stolen) {
            assert_eq!(source, dominate);
            act(&mut stolen, Action::ChooseEffectOption(0));
        }
        pass_until(&mut stolen, |state| {
            state.objects.get(dominate).zone != Zone::Stack
        });
        assert_eq!(stolen.objects.get(elves).controller, caster);
        assert_eq!(stolen.objects.get(elves).zone_change_count, 0);
        for game in [game, stolen] {
            for name in SPELLS {
                for actor in [caster, caster.opponent()] {
                    let mut game = game.clone();
                    give_priority(&mut game, actor);
                    let old = row(&game, bolt).v4.target_contracts.clone();
                    compare_replay(game, |state, reload| {
                        let (offered, can_finish) =
                            menu(state, actor, name, bolt).expect("a target menu");
                        assert!(!can_finish);
                        for player in [P0, P1] {
                            assert!(offered.contains(&Target::Player(player)));
                        }
                        let keeps = offered.contains(&Target::Object(elves));
                        assert_eq!(keeps, name == "Commandeer");
                        if !keeps {
                            return;
                        }
                        answer(state, Some(Target::Object(elves)), reload);
                        priority(state);
                        assert_eq!(row(state, bolt).v4.target_contracts, old);
                        assert_eq!(recorded(state, bolt), [(elves, 0)]);
                        checkpoint(state, reload);
                        settled(state);
                        assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);
                    });
                }
            }
        }
    }
}

/// Swords to Plowshares with one creature in play. Misdirection has nothing
/// else to choose until that creature leaves and comes back.
#[test]
fn issue1399_misdirection_changes_the_only_target_once_it_has_returned() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let (swords, elves) = aim_at_elves(&mut game, caster, "Swords to Plowshares");
        let mut returned = game.clone();
        blink(&mut returned, elves);
        for (mut game, count) in [(game, 0), (returned, 2)] {
            give_priority(&mut game, actor);
            let old = row(&game, swords).v4.target_contracts.clone();
            compare_replay(game, |state, reload| {
                let offered = menu(state, actor, "Misdirection", swords);
                if count == 0 {
                    assert_eq!(offered, None);
                    assert_eq!(row(state, swords).v4.target_contracts, old);
                    assert_eq!(recorded(state, swords), [(elves, 0)]);
                } else {
                    assert_eq!(offered, Some((vec![Target::Object(elves)], false)));
                    answer(state, Some(Target::Object(elves)), reload);
                    priority(state);
                    assert_eq!(recorded(state, swords), [(elves, 0), (elves, 2)]);
                }
                checkpoint(state, reload);
                settled(state);
                assert_eq!(state.objects.get(elves).zone, Zone::Exile);
                assert_eq!(state.players[actor.index()].life, 21);
            });
        }
    }
}

/// `caster` casts Kolaghan's Command: destroy the other player's Myr Enforcer
/// and deal 2 damage to `damaged`, or to that Enforcer too. `caster` keeps
/// priority.
fn command(
    state: &mut GameState,
    caster: PlayerId,
    damaged: Option<Target>,
) -> (ObjectId, ObjectId) {
    let enforcer = put(state, caster.opponent(), "Myr Enforcer", Zone::Battlefield);
    let command = put(state, caster, "Kolaghan's Command", Zone::Hand);
    pool(state, caster, &[ManaColor::B, ManaColor::R], 1);
    cast(state, command, &[]);
    act(state, Action::ChooseSpellMode(5));
    let enforcer_target = Target::Object(enforcer);
    for target in [enforcer_target, damaged.unwrap_or(enforcer_target)] {
        choose_target(state, target);
    }
    priority(state);
    (command, enforcer)
}

/// The other player passes to the creature's controller, who exiles it with
/// Swords to Plowshares. The active player has priority again.
fn exile_own(state: &mut GameState, creature: ObjectId) {
    let player = state.objects.get(creature).controller;
    act(state, Action::Pass);
    let swords = put(state, player, "Swords to Plowshares", Zone::Hand);
    pool(state, player, &[ManaColor::W], 0);
    cast(state, swords, &[Target::Object(creature)]);
    pass_until(state, |state| {
        state.objects.get(creature).zone == Zone::Exile
    });
}

/// The menu for the next slot, and whether the player may leave its target.
fn next_slot(state: &mut GameState) -> (Vec<Target>, bool) {
    match next(state) {
        Decision::ChooseEffectTargets {
            legal_targets,
            can_finish,
            ..
        } => (legal_targets, can_finish),
        other => panic!("expected the next slot, got {other:?}"),
    }
}

/// Commandeer answers both slots of the Command with `targets`. `may_finish`
/// says for each slot whether the player may leave its target instead.
fn commandeer(
    state: &mut GameState,
    actor: PlayerId,
    command: ObjectId,
    targets: [Target; 2],
    may_finish: [bool; 2],
    reload: bool,
) {
    let mut prompt = menu(state, actor, "Commandeer", command).expect("the first slot");
    for slot in [0, 1] {
        let (offered, can_finish) = prompt.clone();
        let target = targets[slot];
        assert!(offered.contains(&target), "{target:?} not in {offered:?}");
        assert_eq!(can_finish, may_finish[slot], "slot {slot}");
        answer(state, Some(target), reload);
        if slot == 0 {
            prompt = next_slot(state);
        }
    }
    priority(state);
    checkpoint(state, reload);
}

#[test]
fn issue1399_commandeer_changes_only_the_slot_of_the_returned_creature() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
        let (command, enforcer) = command(&mut game, caster, Some(Target::Object(elves)));
        blink(&mut game, elves);
        give_priority(&mut game, actor);
        let old = row(&game, command).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let targets = [enforcer, elves].map(Target::Object);
            commandeer(state, actor, command, targets, [false, true], reload);
            let live = StackTargetContractV4::of_object(state, elves);
            assert_ne!(old[1], live);
            assert_eq!(row(state, command).v4.target_contracts, [old[0], live]);
            assert_eq!(
                recorded(state, command),
                [(enforcer, 0), (elves, 0), (enforcer, 0), (elves, 2)]
            );
            settled(state);
            for destroyed in [enforcer, elves] {
                assert_eq!(state.objects.get(destroyed).zone, Zone::Graveyard);
            }
        });
    }
}

/// Both slots name an artifact that has left play. The first can only stay, and
/// that doesn't stop the player from leaving the second alone too.
#[test]
fn issue1399_commandeer_may_leave_two_slots_with_one_departed_target() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let (command, enforcer) = command(&mut game, caster, None);
        exile_own(&mut game, enforcer);
        give_priority(&mut game, actor);
        let old = row(&game, command).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let (offered, can_finish) =
                menu(state, actor, "Commandeer", command).expect("the second slot");
            assert!(!offered.contains(&Target::Object(enforcer)));
            assert!(can_finish);
            answer(state, None, reload);
            priority(state);
            checkpoint(state, reload);
            assert_eq!(row(state, command).v4.target_contracts, old);
            assert_eq!(recorded(state, command), [(enforcer, 0)]);
            settled(state);
            assert_eq!(state.players[caster.index()].life, 20);
            // Swords to Plowshares gave its controller 4 life.
            assert_eq!(state.players[actor.index()].life, 24);
        });
    }
}

/// The Enforcer has come back, or is gone while another artifact is in play. The
/// player can leave that target alone and still change the second one, or leave
/// both (115.7d). With the returned one they can also aim at the new object.
#[test]
fn issue1399_commandeer_may_leave_only_the_first_of_two_targets() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        for returned in [false, true] {
            let mut game = first_main(caster);
            let (command, enforcer) = command(&mut game, caster, Some(Target::Player(actor)));
            let petal = put(&mut game, actor, "Lotus Petal", Zone::Battlefield);
            let life = if returned {
                blink(&mut game, enforcer);
                20
            } else {
                exile_own(&mut game, enforcer);
                // Swords to Plowshares gave its controller 4 life.
                24
            };
            give_priority(&mut game, actor);
            let old = row(&game, command).v4.target_contracts.clone();
            for player in [actor, caster] {
                compare_replay(game.clone(), |state, reload| {
                    let (offered, can_finish) =
                        menu(state, actor, "Commandeer", command).expect("the first slot");
                    assert!(offered.contains(&Target::Object(petal)));
                    assert_eq!(offered.contains(&Target::Object(enforcer)), returned);
                    assert!(can_finish);
                    answer(state, None, reload);
                    let (offered, can_finish) = next_slot(state);
                    assert!(offered.contains(&Target::Player(player)));
                    assert!(!can_finish);
                    answer(state, Some(Target::Player(player)), reload);
                    priority(state);
                    checkpoint(state, reload);
                    assert_eq!(row(state, command).controller, actor);
                    assert_eq!(
                        row(state, command).v4.target_contracts,
                        [old[0], StackTargetContractV4::Player(player)]
                    );
                    settled(state);
                    for untouched in [enforcer, petal] {
                        assert_eq!(state.objects.get(untouched).damage, 0);
                        assert_ne!(state.objects.get(untouched).zone, Zone::Graveyard);
                    }
                    let mut expected = [20; 2];
                    expected[actor.index()] = life;
                    expected[player.index()] -= 2;
                    assert_eq!(lives(state), expected);
                });
            }
            if !returned {
                continue;
            }
            compare_replay(game, |state, reload| {
                let targets = [Target::Object(enforcer), Target::Player(actor)];
                commandeer(state, actor, command, targets, [true, false], reload);
                let live = StackTargetContractV4::of_object(state, enforcer);
                assert_eq!(row(state, command).v4.target_contracts, [live, old[1]]);
                assert_eq!(recorded(state, command), [(enforcer, 0), (enforcer, 2)]);
                settled(state);
                assert_eq!(state.objects.get(enforcer).zone, Zone::Graveyard);
                assert_eq!(state.players[actor.index()].life, 18);
            });
        }
    }
}

/// The part of a save that says what Commandeer is asking for.
fn saved_slot(save: &mut Value) -> Option<&mut Map<String, Value>> {
    match save {
        Value::Array(values) => values.iter_mut().find_map(saved_slot),
        Value::Object(map) => {
            if map.keys().any(|key| key.starts_with("RetargetSlot")) {
                return Some(map);
            }
            map.values_mut().find_map(saved_slot)
        }
        _ => None,
    }
}

fn loads(save: &Value) -> bool {
    let mut state: GameState = serde_json::from_slice(&serde_json::to_vec(save).unwrap()).unwrap();
    !matches!(
        engine::advance_until_decision(&mut state),
        Decision::Halted { .. }
    )
}

/// Only a kept target that came back needs the new kind of saved choice. It
/// loads only as a prompt that the player can really be at.
#[test]
fn issue1399_a_save_records_a_kept_target_only_after_it_came_back() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut there = first_main(caster);
        let (command, enforcer) = command(&mut there, caster, Some(Target::Player(actor)));
        put(&mut there, actor, "Lotus Petal", Zone::Battlefield);
        let mut returned = there.clone();
        blink(&mut returned, enforcer);
        let mut gone = there.clone();
        exile_own(&mut gone, enforcer);

        let spell = row(&there, command).v4.stack_item_id;
        let enforcer = Target::Object(enforcer);
        let plain = json!({"RetargetSlotV1": {
            "spell": spell, "slot": 1, "chosen": [enforcer],
        }});
        let kept = json!({"RetargetSlotAfterKeptV1": {
            "spell": spell, "slot": 1, "chosen": [enforcer], "kept": [0],
        }});
        let mut saves = Vec::new();
        for (game, first, expected) in [
            (&there, Some(enforcer), &plain),
            (&gone, None, &plain),
            (&returned, Some(enforcer), &plain),
            (&returned, None, &kept),
        ] {
            let mut state = game.clone();
            give_priority(&mut state, actor);
            menu(&mut state, actor, "Commandeer", command).expect("the first slot");
            answer(&mut state, first, false);
            next_slot(&mut state);
            let mut save = serde_json::to_value(&state).unwrap();
            let slot = saved_slot(&mut save).expect("Commandeer's prompt").clone();
            assert_eq!(&Value::Object(slot), expected);
            assert!(loads(&save));
            saves.push(save);
        }

        // The Enforcer never left, or is still gone: it isn't a kept target
        // that came back.
        for save in &saves[..2] {
            let mut forged = save.clone();
            *saved_slot(&mut forged).unwrap() = kept.as_object().unwrap().clone();
            assert!(!loads(&forged));
        }
        for (field, value) in [
            ("kept", json!([])),
            ("kept", json!([1])),
            ("kept", json!([0, 0])),
            ("slot", json!(0)),
            ("slot", json!(2)),
            ("chosen", json!([])),
            ("chosen", json!([Target::Player(caster)])),
            ("spell", json!(0)),
        ] {
            let mut forged = saves[3].clone();
            saved_slot(&mut forged).unwrap()["RetargetSlotAfterKeptV1"][field] = value.clone();
            assert!(!loads(&forged), "{field}: {value}");
        }
    }
}

/// Swords to Plowshares has lost its target, and the only other creature is the
/// new controller's own. That player doesn't have to aim at it (115.7d).
#[test]
fn issue1399_commandeer_may_leave_a_target_that_has_died() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let (swords, elves) = aim_at_elves(&mut game, caster, "Swords to Plowshares");
        let enforcer = put(&mut game, actor, "Myr Enforcer", Zone::Battlefield);
        act(&mut game, Action::Pass);
        let bolt = put(&mut game, actor, "Lightning Bolt", Zone::Hand);
        pool(&mut game, actor, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Object(elves)]);
        pass_until(&mut game, |state| {
            state.objects.get(elves).zone == Zone::Graveyard
        });
        give_priority(&mut game, actor);
        let old = row(&game, swords).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let prompt = menu(state, actor, "Commandeer", swords);
            assert_eq!(prompt, Some((vec![Target::Object(enforcer)], true)));
            answer(state, None, reload);
            priority(state);
            checkpoint(state, reload);
            assert_eq!(row(state, swords).v4.target_contracts, old);
            assert_eq!(recorded(state, swords), [(elves, 0)]);
            settled(state);
            assert_eq!(state.objects.get(enforcer).zone, Zone::Battlefield);
            assert_eq!(lives(state), [20, 20]);
        });
    }
}

/// The artifact has left play and there is no other. It stays the target that
/// it was when the Command was cast, without a question, and only the damage
/// moves.
#[test]
fn issue1399_commandeer_keeps_a_departed_target_beside_a_changed_one() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let (command, enforcer) = command(&mut game, caster, Some(Target::Player(actor)));
        exile_own(&mut game, enforcer);
        give_priority(&mut game, actor);
        let old = row(&game, command).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let (offered, can_finish) =
                menu(state, actor, "Commandeer", command).expect("the second slot");
            assert!(offered.contains(&Target::Player(caster)));
            assert!(!offered.contains(&Target::Object(enforcer)));
            assert!(!can_finish);
            answer(state, Some(Target::Player(caster)), reload);
            priority(state);
            checkpoint(state, reload);
            assert_eq!(
                row(state, command).v4.target_contracts,
                [old[0], StackTargetContractV4::Player(caster)]
            );
            assert_eq!(
                recorded(state, command),
                [(enforcer, 0), (enforcer, 0)],
                "a kept slot is recorded again with the changed one"
            );
            settled(state);
            assert_eq!(state.objects.get(enforcer).zone, Zone::Exile);
            assert_eq!(state.players[caster.index()].life, 18);
            // Swords to Plowshares gave its controller 4 life.
            assert_eq!(state.players[actor.index()].life, 24);
        });
    }
}

/// The Command's two target words are separate, so one artifact creature can be
/// both targets. Aiming the first word at the returned one doesn't stop the
/// player from leaving the second with the object that it was (115.7d).
#[test]
fn issue1399_commandeer_may_leave_a_target_that_another_slot_now_names() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let other = put(&mut game, actor, "Myr Enforcer", Zone::Battlefield);
        let (command, enforcer) = command(&mut game, caster, Some(Target::Object(other)));
        blink(&mut game, other);
        give_priority(&mut game, actor);
        let old = row(&game, command).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let (offered, can_finish) =
                menu(state, actor, "Commandeer", command).expect("the first slot");
            assert!(offered.contains(&Target::Object(other)));
            assert!(!can_finish);
            answer(state, Some(Target::Object(other)), reload);
            let (offered, can_finish) = next_slot(state);
            assert!(offered.contains(&Target::Object(other)));
            assert!(can_finish);
            answer(state, None, reload);
            priority(state);
            checkpoint(state, reload);
            let live = StackTargetContractV4::of_object(state, other);
            assert_ne!(old[1], live);
            assert_eq!(row(state, command).v4.target_contracts, [live, old[1]]);
            settled(state);
            assert_eq!(state.objects.get(other).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(enforcer).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(enforcer).damage, 0);
            assert_eq!(lives(state), [20, 20]);
        });
    }
}

/// A token that has died is in no zone, so it can't be shown as a choice. With
/// no other creature in play, Swords to Plowshares keeps it and nobody is asked
/// (#1353).
#[test]
fn issue1353_commandeer_keeps_a_token_that_is_gone_without_asking() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let token = put(&mut game, actor, "Squirrel Token", Zone::Battlefield);
        let swords = put(&mut game, caster, "Swords to Plowshares", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::W], 0);
        cast(&mut game, swords, &[Target::Object(token)]);
        act(&mut game, Action::Pass);
        let bolt = put(&mut game, actor, "Lightning Bolt", Zone::Hand);
        pool(&mut game, actor, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Object(token)]);
        pass_until(&mut game, |state| {
            !state.players[actor.index()].battlefield.contains(&token)
        });
        give_priority(&mut game, actor);
        let old = row(&game, swords).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let prompt = menu(state, actor, "Commandeer", swords);
            // Without the fix there is a prompt, and showing it fails.
            for player in [P0, P1].into_iter().filter(|_| prompt.is_some()) {
                let surface = mtg_kernel::surface_v2::HarnessSurfaceV2::new();
                let shown = mtg_kernel::rl::observe_v2(state, &surface, player, 0);
                assert!(shown.is_ok(), "{player:?} at {prompt:?}: {:?}", shown.err());
            }
            assert_eq!(prompt, None);
            checkpoint(state, reload);
            assert_eq!(row(state, swords).controller, actor);
            assert_eq!(row(state, swords).v4.target_contracts, old);
            assert_eq!(recorded(state, swords), [(token, 0)]);
            settled(state);
            assert_eq!(state.objects.get(swords).zone, Zone::Graveyard);
            assert_eq!(lives(state), [20, 20]);
        });
    }
}

/// Searing Blaze's creature belongs to its target player. A new player makes a
/// creature that was still a legal target illegal, so it can't stay. One that
/// had already left was illegal before and can (115.7d).
#[test]
fn issue1399_commandeer_cannot_leave_a_target_that_its_own_change_made_illegal() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        // Whether the old creature left and came back, and whether it stays.
        for (blinked, leave) in [(false, false), (true, false), (true, true)] {
            let mut game = first_main(caster);
            let theirs = put(&mut game, actor, "Myr Enforcer", Zone::Battlefield);
            let own = put(&mut game, caster, "Myr Enforcer", Zone::Battlefield);
            let blaze = put(&mut game, caster, "Searing Blaze", Zone::Hand);
            pool(&mut game, caster, &[ManaColor::R; 2], 0);
            let targets = [Target::Player(actor), Target::Object(theirs)];
            cast(&mut game, blaze, &targets);
            priority(&mut game);
            if blinked {
                blink(&mut game, theirs);
            }
            give_priority(&mut game, actor);
            let old = row(&game, blaze).v4.target_contracts.clone();
            compare_replay(game, |state, reload| {
                let (offered, can_finish) =
                    menu(state, actor, "Commandeer", blaze).expect("the first slot");
                assert!(offered.contains(&Target::Player(caster)));
                assert!(!can_finish);
                answer(state, Some(Target::Player(caster)), reload);
                let offered = next_slot(state);
                assert_eq!(offered, (vec![Target::Object(own)], blinked));
                answer(state, (!leave).then_some(Target::Object(own)), reload);
                priority(state);
                checkpoint(state, reload);
                let creature = if leave {
                    old[1]
                } else {
                    StackTargetContractV4::of_object(state, own)
                };
                assert_eq!(
                    row(state, blaze).v4.target_contracts,
                    [StackTargetContractV4::Player(caster), creature]
                );
                settled(state);
                assert_eq!(state.players[caster.index()].life, 19);
                assert_eq!(state.players[actor.index()].life, 20);
                assert_eq!(state.objects.get(theirs).damage, 0);
                assert_eq!(state.objects.get(own).damage, u32::from(!leave));
            });
        }
    }
}

/// Changing the Command's first target reports its second one again. Bonecrusher
/// Giant has come back as a new object, which becomes a target only if the
/// player chooses it.
#[test]
fn issue1399_a_returned_creature_that_was_not_chosen_is_not_a_target() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let giant = put(&mut game, actor, "Bonecrusher Giant", Zone::Battlefield);
        let petal = put(&mut game, actor, "Lotus Petal", Zone::Battlefield);
        let (command, enforcer) = command(&mut game, caster, Some(Target::Object(giant)));
        blink(&mut game, giant);
        give_priority(&mut game, actor);
        let old = row(&game, command).v4.target_contracts.clone();
        for chosen in [false, true] {
            compare_replay(game.clone(), |state, reload| {
                let (offered, can_finish) =
                    menu(state, actor, "Commandeer", command).expect("the first slot");
                assert!(offered.contains(&Target::Object(petal)));
                assert!(!can_finish);
                answer(state, Some(Target::Object(petal)), reload);
                let (offered, can_finish) = next_slot(state);
                assert!(offered.contains(&Target::Object(giant)));
                assert!(can_finish);
                answer(state, chosen.then_some(Target::Object(giant)), reload);
                priority(state);
                checkpoint(state, reload);
                let live = StackTargetContractV4::of_object(state, giant);
                assert_ne!(old[1], live);
                assert_eq!(
                    row(state, command).v4.target_contracts,
                    [
                        StackTargetContractV4::of_object(state, petal),
                        if chosen { live } else { old[1] }
                    ]
                );
                settled(state);
                assert_eq!(state.objects.get(petal).zone, Zone::Graveyard);
                assert_eq!(state.objects.get(enforcer).zone, Zone::Battlefield);
                assert_eq!(state.objects.get(giant).damage, 2 * u32::from(chosen));
                // The Giant hit the player who aimed the Command at it and the
                // one who cast Ephemerate on it.
                assert_eq!(state.players[caster.index()].life, 18);
                assert_eq!(
                    state.players[actor.index()].life,
                    if chosen { 16 } else { 18 }
                );
            });
        }
    }
}

#[test]
fn issue1399_chandra_copies_a_spell_aimed_at_the_returned_creature() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let (mut game, chandra) = with_chandra(caster);
        let (bolt, elves) = aim_at_elves(&mut game, caster, "Lightning Bolt");
        blink(&mut game, elves);
        give_priority(&mut game, actor);
        for name in SPELLS {
            compare_replay(game.clone(), |state, reload| {
                let (offered, _) = menu(state, actor, name, bolt).expect("a target menu");
                assert!(offered.contains(&Target::Object(elves)));
                answer(state, Some(Target::Object(elves)), reload);
                priority(state);
                checkpoint(state, reload);
                let [bolt_row, trigger] = state.stack.as_slice() else {
                    panic!("expected Bolt and Chandra's trigger");
                };
                assert_eq!(snapshot(trigger), bolt_row);
                let live = StackTargetContractV4::of_object(state, elves);
                assert_eq!(bolt_row.v4.target_contracts, [live]);
                assert!(matches!(
                    settle(state),
                    Some(Decision::ChooseEffectTargets {
                        player,
                        source,
                        can_finish: true,
                        ..
                    }) if (player, source) == (caster, chandra)
                ));
                checkpoint(state, reload);
                act(state, Action::FinishEffectSelection);
                // The copy resolves first and hits the returned creature.
                pass_until(state, |state| state.stack.len() == 1);
                assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);
                settled(state);
                assert_eq!(lives(state), [20, 20]);
            });
        }
    }
}

/// Storm's record of the cast follows a change of the incarnation alone. The
/// copy inherits the returned Elves and hits them.
#[test]
fn issue1399_storm_copies_a_spell_aimed_at_the_returned_creature() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let elves = put(&mut game, actor, "Llanowar Elves", Zone::Battlefield);
        let petal = put(&mut game, caster, "Lotus Petal", Zone::Hand);
        cast(&mut game, petal, &[]);
        settled(&mut game);
        let shot = put(&mut game, caster, "Grapeshot", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 1);
        cast(&mut game, shot, &[Target::Object(elves)]);
        priority(&mut game);
        blink(&mut game, elves);
        give_priority(&mut game, actor);
        for name in SPELLS {
            compare_replay(game.clone(), |state, reload| {
                let (offered, _) = menu(state, actor, name, shot).expect("a target menu");
                assert!(offered.contains(&Target::Object(elves)));
                answer(state, Some(Target::Object(elves)), reload);
                priority(state);
                checkpoint(state, reload);
                let live = StackTargetContractV4::of_object(state, elves);
                assert_eq!(row(state, shot).v4.target_contracts, [live]);
                assert!(matches!(
                    settle(state),
                    Some(Decision::ChooseEffectTargets {
                        player,
                        can_finish: true,
                        ..
                    }) if player == caster
                ));
                let mut copies = state.stack.iter().filter(|row| row.is_copy);
                let copy = copies.next().expect("one copy for Lotus Petal");
                assert!(copies.next().is_none());
                assert_eq!(copy.v4.target_contracts, [live]);
                answer(state, None, reload);
                // The copy resolves first and hits the returned creature.
                pass_until(state, |state| state.stack.len() == 1);
                assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);
                settled(state);
                assert_eq!(lives(state), [20, 20]);
            });
        }
    }
}

/// Mystic Confluence counters a spell and returns two creatures, the first of
/// which has left and come back. Commandeer can take the place of the spell
/// (#1346). A save after the player kept the first creature knows that menu too.
#[test]
fn issue1346_commandeer_is_a_choice_before_a_target_that_came_back() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let mut game = first_main(caster);
        let creatures = [(); 2].map(|_| put(&mut game, caster, "Myr Enforcer", Zone::Battlefield));
        let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Player(other)]);
        act(&mut game, Action::Pass);
        let confluence = put(&mut game, other, "Mystic Confluence", Zone::Hand);
        pool(&mut game, other, &[ManaColor::U; 2], 3);
        cast(&mut game, confluence, &[]);
        // Counter a spell and return two creatures.
        act(&mut game, Action::ChooseSpellMode(3));
        for target in [bolt, creatures[0], creatures[1]] {
            choose_target(&mut game, Target::Object(target));
        }
        priority(&mut game);
        blink(&mut game, creatures[0]);
        let old = row(&game, confluence).v4.target_contracts.clone();
        for turns_to_itself in [false, true] {
            compare_replay(game.clone(), |state, reload| {
                let (offered, can_finish) =
                    menu(state, caster, "Commandeer", confluence).expect("the first slot");
                let commandeer = state.stack.last().unwrap().source;
                assert_eq!(offered, [bolt, commandeer].map(Target::Object));
                assert!(!can_finish);
                let itself = StackTargetContractV4::of_object(state, commandeer);
                let countered = if turns_to_itself { commandeer } else { bolt };
                answer(state, Some(Target::Object(countered)), reload);
                let (offered, can_finish) = next_slot(state);
                assert!(offered.contains(&Target::Object(creatures[0])));
                assert!(can_finish);
                answer(state, None, reload);
                let (offered, can_finish) = next_slot(state);
                assert!(offered.contains(&Target::Object(creatures[1])));
                assert!(!can_finish);
                answer(state, Some(Target::Object(creatures[1])), reload);
                priority(state);
                checkpoint(state, reload);
                let first = if turns_to_itself { itself } else { old[0] };
                assert_eq!(
                    row(state, confluence).v4.target_contracts,
                    [first, old[1], old[2]]
                );
                pass_until(state, |state| {
                    state.objects.get(confluence).zone == Zone::Graveyard
                });
                let zones = [bolt, creatures[0], creatures[1]].map(|id| state.objects.get(id).zone);
                let bolt_zone = if turns_to_itself {
                    Zone::Stack
                } else {
                    Zone::Graveyard
                };
                assert_eq!(zones, [bolt_zone, Zone::Battlefield, Zone::Hand]);
            });
        }
    }
}
