//! Two spells that target each other (#1346), on `main` without the fix. The
//! Flusterstorm test is expected to fail there. The Counterspell test is
//! expected to pass.
use super::*;
use mtg_kernel::state::StackItem;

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

fn row(state: &GameState, source: ObjectId) -> &StackItem {
    state
        .stack
        .iter()
        .find(|row| row.source == source)
        .expect("the spell is on the stack")
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn lives(state: &GameState) -> [i32; 2] {
    state.players.each_ref().map(|player| player.life)
}

/// Both players can be shown the game as it is.
fn shown(state: &GameState) {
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
