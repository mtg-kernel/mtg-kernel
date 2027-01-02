//! Commandeer on a spell whose target is gone, with no other legal one
//! (#1353). The spell keeps that target and nobody is asked: it is in no zone,
//! so no player could be shown it as a choice.
use super::chandra_copy::{checkpoint, compare_replay};
use super::mutual_targets::menu;
use super::*;
use mtg_kernel::state::StackItem;

fn row(state: &GameState, source: ObjectId) -> &StackItem {
    state
        .stack
        .iter()
        .find(|row| row.source == source)
        .expect("the spell is on the stack")
}

/// `actor` has priority and takes `spell` with Commandeer. No question comes,
/// and the spell keeps the targets it was cast with.
fn taken_without_a_question(state: &mut GameState, actor: PlayerId, spell: ObjectId, reload: bool) {
    let old = row(state, spell).v4.target_contracts.clone();
    let commandeer = put(state, actor, "Commandeer", Zone::Hand);
    pool(state, actor, &[ManaColor::U; 2], 5);
    cast(state, commandeer, &[Target::Object(spell)]);
    // Fails at any other decision than priority.
    pass_until(state, |state| {
        let asked = engine::advance_until_decision(&mut state.clone());
        assert!(
            matches!(asked, Decision::CastSpellOrPass { .. }),
            "nobody can change the target: {asked:?}"
        );
        state.objects.get(commandeer).zone == Zone::Graveyard
    });
    checkpoint(state, reload);
    assert_eq!(row(state, spell).controller, actor);
    assert_eq!(row(state, spell).v4.target_contracts, old);
    settled(state);
    assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
}

/// A token that has died is in no zone. There is no other creature in play.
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
        // The active player has priority again.
        act(&mut game, Action::Pass);
        compare_replay(game, |state, reload| {
            taken_without_a_question(state, actor, swords, reload);
            let lives = state.players.each_ref().map(|player| player.life);
            assert_eq!(lives, [20, 20]);
        });
    }
}

/// Two Stifles are aimed at one trigger, and the upper one counters it. An
/// ability that has left the stack can't be captured as a target again.
#[test]
fn issue1353_commandeer_keeps_an_ability_that_is_gone_without_asking() {
    for caster in [P0, P1] {
        let actor = caster.opponent();
        let mut game = first_main(actor);
        let inspector = put(&mut game, actor, "Thraben Inspector", Zone::Hand);
        pool(&mut game, actor, &[ManaColor::W], 0);
        cast(&mut game, inspector, &[]);
        pass_until(&mut game, |state| {
            state.objects.get(inspector).zone == Zone::Battlefield && !state.stack.is_empty()
        });
        let [investigate] = game.stack.as_slice() else {
            panic!("expected only the Inspector's trigger");
        };
        let investigate = Target::StackItem(investigate.v4.stack_item_id);
        act(&mut game, Action::Pass);
        let [lower, upper] = [(); 2].map(|()| {
            let stifle = put(&mut game, caster, "Stifle", Zone::Hand);
            pool(&mut game, caster, &[ManaColor::U], 0);
            cast(&mut game, stifle, &[investigate]);
            priority(&mut game);
            stifle
        });
        pass_until(&mut game, |state| {
            state.objects.get(upper).zone == Zone::Graveyard
        });
        assert_eq!(game.stack.len(), 1);
        compare_replay(game, |state, reload| {
            taken_without_a_question(state, actor, lower, reload);
            // The countered trigger made no Clue.
            assert_eq!(state.players[actor.index()].battlefield, [inspector]);
        });
    }
}

/// Two Counterspells are aimed at one Lightning Bolt, and the upper one counters
/// it. Commandeer itself would be the only new target for the lower one, so it
/// isn't offered (#1346), and the lower one finds its target gone.
#[test]
fn issue1346_commandeer_is_not_offered_alone() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let mut game = first_main(caster);
        let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[Target::Player(other)]);
        act(&mut game, Action::Pass);
        let [lower, upper] = [(); 2].map(|()| {
            let counter = put(&mut game, other, "Counterspell", Zone::Hand);
            pool(&mut game, other, &[ManaColor::U; 2], 0);
            cast(&mut game, counter, &[Target::Object(bolt)]);
            priority(&mut game);
            counter
        });
        pass_until(&mut game, |state| {
            state.objects.get(upper).zone == Zone::Graveyard
        });
        assert_eq!(game.objects.get(bolt).zone, Zone::Graveyard);
        compare_replay(game, |state, reload| {
            taken_without_a_question(state, caster, lower, reload);
            let lives = state.players.each_ref().map(|player| player.life);
            assert_eq!(lives, [20, 20]);
        });
    }
}

/// Cast into the Fire is aimed at a token, which then dies, and at a creature.
/// It can't have the creature as both targets (CR 115.3). If no third one is
/// there, both targets stay, whatever `actor` answers, and the creature takes 1
/// damage. Otherwise the third one becomes the second target.
#[test]
fn issue1353_commandeer_gives_a_spell_no_target_twice() {
    for (caster, with_third) in [(P0, false), (P0, true), (P1, false), (P1, true)] {
        let actor = caster.opponent();
        let mut game = first_main(caster);
        let mut enters = |name| put(&mut game, actor, name, Zone::Battlefield);
        let token = Target::Object(enters("Squirrel Token"));
        let inspector = enters("Thraben Inspector");
        let creature = Target::Object(inspector);
        let third = with_third.then(|| enters("Delver of Secrets"));
        let fire = put(&mut game, caster, "Cast into the Fire", Zone::Hand);
        pool(&mut game, caster, &[ManaColor::R], 1);
        cast(&mut game, fire, &[]);
        assert!(matches!(next(&mut game), Decision::ChooseSpellMode { .. }));
        act(&mut game, Action::ChooseSpellMode(0));
        for target in [token, creature] {
            choose_target(&mut game, target);
        }
        priority(&mut game);
        act(&mut game, Action::Pass);
        let bolt = put(&mut game, actor, "Lightning Bolt", Zone::Hand);
        pool(&mut game, actor, &[ManaColor::R], 0);
        cast(&mut game, bolt, &[token]);
        pass_until(&mut game, |state| {
            state.objects.get(bolt).zone == Zone::Graveyard
        });
        // The active player has priority again.
        act(&mut game, Action::Pass);
        let old = row(&game, fire).v4.target_contracts.clone();
        compare_replay(game, |state, reload| {
            let offered = menu(state, actor, "Commandeer", fire);
            let mut legal = vec![creature];
            legal.extend(third.map(Target::Object));
            assert_eq!(offered, Some((legal, false)));
            checkpoint(state, reload);
            act(state, Action::ChooseEffectTarget(creature));
            if let Some(third) = third {
                let third = Target::Object(third);
                match next(state) {
                    Decision::ChooseEffectTargets { legal_targets, .. } => {
                        assert_eq!(legal_targets, [third]);
                    }
                    other => panic!("expected the second target: {other:?}"),
                }
                checkpoint(state, reload);
                act(state, Action::ChooseEffectTarget(third));
                priority(state);
                assert_eq!(row(state, fire).targets, [creature, third]);
            } else {
                priority(state);
                assert_eq!(row(state, fire).targets, [token, creature]);
                assert_eq!(row(state, fire).v4.target_contracts, old);
            }
            checkpoint(state, reload);
            assert_eq!(row(state, fire).controller, actor);
            settled(state);
            assert_eq!(state.objects.get(inspector).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(inspector).damage, 1);
            if let Some(delver) = third {
                assert_eq!(state.objects.get(delver).zone, Zone::Graveyard);
            }
        });
    }
}
