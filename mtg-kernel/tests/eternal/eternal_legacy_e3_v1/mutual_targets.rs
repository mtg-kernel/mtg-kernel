//! Two spells that target each other (#1346). While one of them resolves, the
//! engine holds it off the stack, but it is still there for the other one
//! (CR 608.2n).
use super::chandra_copy::{checkpoint, compare_replay};
use super::*;
use mtg_kernel::state::{StackItem, StackTargetContractV4};

pub(super) fn row(state: &GameState, source: ObjectId) -> &StackItem {
    state
        .stack
        .iter()
        .find(|row| row.source == source)
        .expect("the spell is on the stack")
}

pub(super) fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

pub(super) fn lives(state: &GameState) -> [i32; 2] {
    state.players.each_ref().map(|player| player.life)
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

/// Both players can be shown the game as it is.
pub(super) fn shown(state: &GameState) {
    let surface = mtg_kernel::surface_v2::HarnessSurfaceV2::new();
    for player in [P0, P1] {
        let shown = mtg_kernel::rl::observe_v2(state, &surface, player, 0);
        assert!(shown.is_ok(), "{player:?}: {:?}", shown.err());
    }
}

/// `caster` casts Lightning Bolt at the other player, who answers with
/// `lower`. `caster` aims `upper` at that, and the other player turns `lower`
/// from the Bolt to `upper` with Misdirection. Returns the Bolt, `lower` and
/// `upper`. `caster` has priority, and Storm triggers may still be waiting.
fn mutual(caster: PlayerId, lower: &str, upper: &str) -> (GameState, [ObjectId; 3]) {
    let other = caster.opponent();
    let mut state = first_main(caster);
    let bolt = put(&mut state, caster, "Lightning Bolt", Zone::Hand);
    let first = put(&mut state, other, lower, Zone::Hand);
    let second = put(&mut state, caster, upper, Zone::Hand);
    let redirect = put(&mut state, other, "Misdirection", Zone::Hand);
    let mana = |name: &str| vec![ManaColor::U; if name == "Flusterstorm" { 1 } else { 2 }];
    pool(&mut state, caster, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(other)]);
    act(&mut state, Action::Pass);
    pool(&mut state, other, &mana(lower), 0);
    cast(&mut state, first, &[Target::Object(bolt)]);
    act(&mut state, Action::Pass);
    pool(&mut state, caster, &mana(upper), 0);
    cast(&mut state, second, &[Target::Object(first)]);
    act(&mut state, Action::Pass);
    pool(&mut state, other, &[ManaColor::U; 2], 3);
    cast(&mut state, redirect, &[Target::Object(first)]);
    assert!(matches!(
        settle(&mut state),
        Some(Decision::ChooseEffectTargets { player, source, legal_targets, .. })
            if player == other
                && source == redirect
                && legal_targets.contains(&Target::Object(second))
    ));
    act(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(second)),
    );
    assert!(matches!(
        next(&mut state),
        Decision::CastSpellOrPass { player, .. } if player == caster
    ));
    assert_eq!(zone(&state, redirect), Zone::Graveyard);
    for (spell, target) in [(first, second), (second, first)] {
        let row = row(&state, spell);
        assert_eq!(row.targets, [Target::Object(target)]);
        assert_eq!(
            row.v4.target_contracts,
            [StackTargetContractV4::of_object(&state, target)]
        );
    }
    (state, [bolt, first, second])
}

#[test]
fn issue1346_a_counterspell_counters_the_counterspell_aimed_at_it() {
    for caster in [P0, P1] {
        let (game, [bolt, lower, upper]) = mutual(caster, "Counterspell", "Counterspell");
        compare_replay(game, |state, reload| {
            shown(state);
            checkpoint(state, reload);
            pass_until(state, |state| zone(state, upper) == Zone::Graveyard);
            assert_eq!(zone(state, lower), Zone::Graveyard);
            let [left] = state.stack.as_slice() else {
                panic!("only the Bolt is left: {:?}", state.stack);
            };
            assert_eq!(left.source, bolt);
            shown(state);
            checkpoint(state, reload);
            settled(state);
            assert_eq!(lives(state)[caster.index()], 20);
            assert_eq!(lives(state)[caster.opponent().index()], 17);
        });
    }
}

/// `caster`'s Flusterstorm waits for the other player to pay {1} for theirs,
/// which is aimed back at it. The game can be shown and saved there. Returns
/// the game at that question.
fn at_the_payment(caster: PlayerId) -> (GameState, [ObjectId; 3]) {
    let other = caster.opponent();
    let (mut state, spells) = mutual(caster, "Flusterstorm", "Flusterstorm");
    let [bolt, _, upper] = spells;
    let mut copies = 0;
    loop {
        match settle(&mut state) {
            // Two spells were cast before the upper Flusterstorm. Its copies
            // go to the Bolt, whose controller has no mana to pay with.
            Some(Decision::ChooseEffectTargets {
                player,
                source,
                legal_targets,
                ..
            }) if copies < 2 => {
                assert_eq!((player, source), (caster, upper));
                let bolt = Target::Object(bolt);
                assert!(legal_targets.contains(&bolt));
                act(&mut state, Action::ChooseEffectTarget(bolt));
                copies += 1;
                if copies == 2 {
                    // Only now, so that the pool is there for the original.
                    priority(&mut state);
                    pool(&mut state, other, &[], 1);
                }
            }
            Some(Decision::ChooseEffectBoolean { player, source, .. }) => {
                assert_eq!((player, source), (other, upper));
                break;
            }
            decision => panic!("expected the upper Flusterstorm: {decision:?}"),
        }
    }
    assert_eq!(copies, 2);
    assert_eq!(zone(&state, bolt), Zone::Graveyard);
    assert_eq!(state.stack.last().unwrap().source, upper);
    (state, spells)
}

#[test]
fn issue1346_a_flusterstorm_waits_for_the_controller_of_the_one_aimed_at_it() {
    for caster in [P0, P1] {
        let (game, [_, lower, upper]) = at_the_payment(caster);
        for pays in [false, true] {
            compare_replay(game.clone(), |state, reload| {
                shown(state);
                checkpoint(state, reload);
                act(state, Action::ChooseEffectBoolean(pays));
                priority(state);
                shown(state);
                checkpoint(state, reload);
                assert_eq!(zone(state, upper), Zone::Graveyard);
                assert_eq!(
                    zone(state, lower),
                    if pays { Zone::Stack } else { Zone::Graveyard }
                );
                // The lower one's Storm trigger still makes a copy of it, whose
                // target has left the stack.
                while let Some(decision) = settle(state) {
                    let Decision::ChooseEffectTargets { source, .. } = decision else {
                        panic!("expected the copy's target: {decision:?}");
                    };
                    assert_eq!(source, lower);
                    shown(state);
                    act(state, Action::FinishEffectSelection);
                }
                assert_eq!(zone(state, lower), Zone::Graveyard);
                assert_eq!(lives(state), [20, 20]);
            });
        }
    }
}

/// Whether a save of `state` is refused before or when `answer` is applied.
fn refused(state: &GameState, answer: Option<Action>) -> bool {
    let saved = serde_json::to_vec(state).unwrap();
    let Ok(mut state) = serde_json::from_slice::<GameState>(&saved) else {
        return true;
    };
    let halted = |state: &mut GameState| {
        matches!(
            engine::advance_until_decision(state),
            Decision::Halted { .. }
        )
    };
    if halted(&mut state) {
        return true;
    }
    let Some(answer) = answer else {
        return false;
    };
    engine::step(&mut state, answer).is_err() || halted(&mut state)
}

/// Games whose stack doesn't have the row of `upper` exactly once.
fn broken_rows(state: &GameState, upper: ObjectId) -> Vec<(&'static str, GameState)> {
    let at = state
        .stack
        .iter()
        .position(|row| row.source == upper)
        .expect("the spell is on the stack");
    let real = state.stack[at].clone();
    let edit = |alter: &dyn Fn(&mut Vec<StackItem>)| {
        let mut state = state.clone();
        alter(&mut state.stack);
        state
    };
    vec![
        (
            "missing",
            edit(&|stack| {
                stack.remove(at);
            }),
        ),
        ("duplicate", edit(&|stack| stack.insert(at, real.clone()))),
        (
            "duplicate with another id",
            edit(&|stack| {
                let mut other = real.clone();
                other.v4.stack_item_id.0 += 1000;
                stack.insert(at, other);
            }),
        ),
        (
            "another controller",
            edit(&|stack| {
                let mut other = real.clone();
                other.controller = other.controller.opponent();
                stack.insert(at, other);
            }),
        ),
        (
            "another object with its id",
            edit(&|stack| {
                stack[0].v4.stack_item_id = real.v4.stack_item_id;
            }),
        ),
        (
            "another incarnation",
            edit(&|stack| {
                let mut other = real.clone();
                let source = other.v4.source_contract.as_mut().unwrap();
                source.zone_change_count += 1;
                stack.insert(at, other);
            }),
        ),
    ]
}

#[test]
fn issue1346_a_missing_duplicate_or_conflicting_row_is_still_refused() {
    for caster in [P0, P1] {
        // Both players have passed, and the upper Counterspell resolves next.
        let (mut state, [_, _, upper]) = mutual(caster, "Counterspell", "Counterspell");
        act(&mut state, Action::Pass);
        act(&mut state, Action::Pass);
        assert!(!refused(&state, None));
        for (case, state) in broken_rows(&state, upper) {
            assert!(refused(&state, None), "{case}");
        }

        let (state, [_, _, upper]) = at_the_payment(caster);
        for pays in [false, true] {
            let answer = Some(Action::ChooseEffectBoolean(pays));
            assert!(!refused(&state, answer.clone()));
            for (case, state) in broken_rows(&state, upper) {
                assert!(refused(&state, answer.clone()), "{case}, pays: {pays}");
            }
        }
    }
}

/// The lower Flusterstorm names the wrong controller for the one it targets.
/// Nobody took control of that one, so the save isn't real. A Counterspell
/// doesn't check the targets of the spell that it counters.
#[test]
fn issue1346_a_target_with_the_wrong_controller_is_still_refused() {
    let forge = |state: &GameState, lower: ObjectId| {
        let mut state = state.clone();
        let row = state.stack.iter_mut().find(|row| row.source == lower);
        let [StackTargetContractV4::Object { controller, .. }] =
            row.unwrap().v4.target_contracts.as_mut_slice()
        else {
            panic!("the lower spell targets a spell");
        };
        *controller = controller.opponent();
        state
    };
    for caster in [P0, P1] {
        let (state, [_, lower, _]) = at_the_payment(caster);
        let answer = Some(Action::ChooseEffectBoolean(false));
        assert!(!refused(&state, answer.clone()));
        assert!(refused(&forge(&state, lower), answer));
    }
}

/// The other player takes the upper Counterspell with Commandeer after the
/// lower one was aimed at it. The lower one still names its old controller, and
/// the upper one counters it all the same.
#[test]
fn issue1346_a_stolen_counterspell_counters_the_one_aimed_at_it() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut game, [bolt, lower, upper]) = mutual(caster, "Counterspell", "Counterspell");
        act(&mut game, Action::Pass);
        let aimed = row(&game, lower).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let (offered, can_finish) =
                menu(state, other, "Commandeer", upper).expect("a target menu");
            assert!(offered.contains(&Target::Object(lower)));
            assert!(!can_finish);
            checkpoint(state, reload);
            act(state, Action::ChooseEffectTarget(Target::Object(lower)));
            priority(state);
            assert_eq!(row(state, upper).controller, other);
            assert_eq!(row(state, lower).v4.target_contracts, aimed);
            assert_ne!(aimed, [StackTargetContractV4::of_object(state, upper)]);
            shown(state);
            checkpoint(state, reload);
            pass_until(state, |state| zone(state, upper) == Zone::Graveyard);
            assert_eq!(zone(state, lower), Zone::Graveyard);
            assert_eq!(zone(state, bolt), Zone::Stack);
            shown(state);
            checkpoint(state, reload);
            settled(state);
            assert_eq!(lives(state)[caster.index()], 20);
            assert_eq!(lives(state)[other.index()], 17);
        });
    }
}

/// `caster` casts Lightning Bolt and the other player aims `name` at it.
/// `caster` has priority. Returns the Bolt and that spell.
fn countered_bolt(caster: PlayerId, name: &str) -> (GameState, ObjectId, ObjectId) {
    let other = caster.opponent();
    let mut state = first_main(caster);
    let bolt = put(&mut state, caster, "Lightning Bolt", Zone::Hand);
    pool(&mut state, caster, &[ManaColor::R], 0);
    cast(&mut state, bolt, &[Target::Player(other)]);
    act(&mut state, Action::Pass);
    let counter = put(&mut state, other, name, Zone::Hand);
    pool(&mut state, other, &[ManaColor::U; 2], 1);
    cast(&mut state, counter, &[Target::Object(bolt)]);
    act(&mut state, Action::Pass);
    (state, bolt, counter)
}

/// `caster` turns the spell that is aimed at their Lightning Bolt to `changer`
/// itself, which is still on the stack while it resolves (CR 608.2n). That spell
/// finds it gone and does nothing.
fn turns_a_counterspell_to_itself(changer: &str) {
    for caster in [P0, P1] {
        for name in ["Counterspell", "Arcane Denial"] {
            let (game, bolt, counter) = countered_bolt(caster, name);
            // Commandeer also takes the spell, and may leave its target.
            let (holder, others) = if changer == "Commandeer" {
                (caster, vec![Target::Object(bolt)])
            } else {
                (caster.opponent(), vec![])
            };
            compare_replay(game, |state, reload| {
                let (mut offered, can_finish) =
                    menu(state, caster, changer, counter).expect("a target menu");
                let turning = state.stack.last().unwrap().source;
                let itself = Target::Object(turning);
                assert_eq!((offered.pop(), can_finish), (Some(itself), false), "{name}");
                assert_eq!(offered, others, "{name}");
                let chosen = StackTargetContractV4::of_object(state, turning);
                shown(state);
                checkpoint(state, reload);
                act(state, Action::ChooseEffectTarget(itself));
                priority(state);
                assert_eq!(zone(state, turning), Zone::Graveyard);
                let turned = row(state, counter);
                assert_eq!(turned.controller, holder);
                assert_eq!(turned.targets, [itself]);
                assert_eq!(turned.v4.target_contracts, [chosen]);
                shown(state);
                checkpoint(state, reload);
                pass_until(state, |state| zone(state, counter) == Zone::Graveyard);
                assert_eq!(zone(state, bolt), Zone::Stack);
                settled(state);
                assert_eq!(lives(state)[caster.index()], 20);
                assert_eq!(lives(state)[caster.opponent().index()], 17);
            });
        }
    }
}

/// No other spell is there, so Misdirection has to take itself.
#[test]
fn issue1346_misdirection_turns_a_counterspell_to_itself() {
    turns_a_counterspell_to_itself("Misdirection");
}

#[test]
fn issue1346_commandeer_turns_a_counterspell_to_itself() {
    turns_a_counterspell_to_itself("Commandeer");
}

/// Mindbreak Trap is aimed at two Lightning Bolts, and `caster` counters the
/// first one. If `caster` then takes the Trap with Commandeer, it can have the
/// other Bolt and Commandeer as its targets, in either order, but not the Bolt
/// twice (CR 115.3). It exiles that Bolt.
#[test]
fn issue1346_commandeer_is_one_of_two_new_targets() {
    for (caster, itself_first) in [(P0, false), (P0, true), (P1, false), (P1, true)] {
        let other = caster.opponent();
        let mut game = first_main(caster);
        let [gone, bolt] = [(); 2].map(|()| {
            let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
            pool(&mut game, caster, &[ManaColor::R], 0);
            cast(&mut game, bolt, &[Target::Player(other)]);
            priority(&mut game);
            bolt
        });
        act(&mut game, Action::Pass);
        let trap = put(&mut game, other, "Mindbreak Trap", Zone::Hand);
        pool(&mut game, other, &[ManaColor::U; 2], 2);
        cast(&mut game, trap, &[gone, bolt].map(Target::Object));
        if matches!(next(&mut game), Decision::ChooseTargets { .. }) {
            act(&mut game, Action::FinishEffectSelection);
        }
        priority(&mut game);
        act(&mut game, Action::Pass);
        let counter = put(&mut game, caster, "Counterspell", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::U; 2], 0);
        cast(&mut game, counter, &[Target::Object(gone)]);
        pass_until(&mut game, |state| zone(state, counter) == Zone::Graveyard);
        assert_eq!(zone(&game, gone), Zone::Graveyard);
        compare_replay(game, |state, reload| {
            let offered = menu(state, caster, "Commandeer", trap);
            let turning = state.stack.last().unwrap().source;
            let [bolt_target, itself] = [bolt, turning].map(Target::Object);
            assert_eq!(offered, Some((vec![bolt_target, itself], false)));
            let chosen = StackTargetContractV4::of_object(state, turning);
            let picks = if itself_first {
                [itself, bolt_target]
            } else {
                [bolt_target, itself]
            };
            shown(state);
            checkpoint(state, reload);
            act(state, Action::ChooseEffectTarget(picks[0]));
            match next(state) {
                Decision::ChooseEffectTargets {
                    legal_targets,
                    can_finish,
                    ..
                } => assert_eq!((legal_targets, can_finish), (vec![picks[1]], false)),
                other => panic!("expected the second target: {other:?}"),
            }
            shown(state);
            checkpoint(state, reload);
            act(state, Action::ChooseEffectTarget(picks[1]));
            priority(state);
            assert_eq!(zone(state, turning), Zone::Graveyard);
            let turned = row(state, trap);
            assert_eq!(turned.controller, caster);
            assert_eq!(turned.targets, picks);
            assert!(turned.v4.target_contracts.contains(&chosen));
            shown(state);
            checkpoint(state, reload);
            settled(state);
            assert_eq!(zone(state, bolt), Zone::Exile);
            assert_eq!(zone(state, turning), Zone::Graveyard);
            assert_eq!(lives(state), [20, 20]);
        });
    }
}
