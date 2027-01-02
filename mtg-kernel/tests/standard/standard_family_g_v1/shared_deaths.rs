//! #1796 in the Standard build: a creature that Tishana's Tidebinder stripped of
//! its abilities has no death trigger when both die in the same combat (704.3,
//! 603.10a).
//!
//! The report plays this with Solemn Simulacrum. That card is only in the Limited
//! build, which has no Tidebinder. Enduring Innocence stands in for it: it is in
//! the black-white Standard deck, and the Tidebinder in the blue-black one.
use super::*;

const TIDEBINDER: &str = "Tishana's Tidebinder";

/// Passes priority until `stop` holds at a decision.
fn pass_until(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..100 {
        let decision = next(state);
        if stop(state, &decision) {
            return decision;
        }
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
        crate::issue_v1::step(state, Action::Pass).unwrap();
    }
    panic!("never reached the expected decision");
}

fn has_priority(decision: &Decision, seat: PlayerId) -> bool {
    matches!(decision, Decision::CastSpellOrPass { player, .. } if *player == seat)
}

/// `owner`'s Llanowar Elves enter under their Enduring Innocence. The opponent
/// casts Tishana's Tidebinder in response to the draw trigger and counters it if
/// `strips`. Returns the game with an empty stack, Innocence and the Tidebinder.
fn stripped_innocence(
    owner: PlayerId,
    tidebinder_first: bool,
    strips: bool,
) -> (GameState, ObjectId, ObjectId) {
    let caster = owner.opponent();
    let mut state = ready(Step::Main1);
    state.active_player = owner;
    state.priority_player = owner;
    let early = tidebinder_first.then(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
    let innocence = put(&mut state, owner, "Enduring Innocence", Zone::Battlefield);
    let tidebinder = early.unwrap_or_else(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
    assert_eq!(tidebinder < innocence, tidebinder_first);

    let elves = put(&mut state, owner, "Llanowar Elves", Zone::Hand);
    state.players[owner.index()].mana_pool = pool(&[(ManaColor::G, 1)], 0);
    cast(&mut state, elves, &[]);
    pass_until(&mut state, |state, decision| {
        has_priority(decision, caster) && state.stack.iter().any(|item| item.source == innocence)
    });
    let draw = Target::StackItem(state.stack.last().unwrap().v4.stack_item_id);
    state.players[caster.index()].mana_pool = pool(&[(ManaColor::U, 1)], 2);
    cast(&mut state, tidebinder, &[]);
    let choice = pass_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseTargets { .. })
    });
    assert!(
        matches!(&choice, Decision::ChooseTargets { legal_targets, can_finish: true, .. }
            if legal_targets.contains(&draw)),
        "{choice:?}"
    );
    let answer = if strips {
        Action::ChooseTarget(draw)
    } else {
        Action::FinishEffectSelection
    };
    crate::issue_v1::step(&mut state, answer).unwrap();
    settled(&mut state);
    assert_eq!(state.objects.get(tidebinder).zone, Zone::Battlefield);
    (state, innocence, tidebinder)
}

#[test]
fn issue1796_a_stripped_creature_has_no_death_trigger_beside_the_tidebinder() {
    // No build has both cards of the report: `mtg-kernel/build.rs` adds either the
    // Standard or the Limited card list (`extension_path`).
    for owner in [PlayerId::P0, PlayerId::P1] {
        for (tidebinder_first, strips) in
            [(true, true), (false, true), (true, false), (false, false)]
        {
            let (live, innocence, tidebinder) = stripped_innocence(owner, tidebinder_first, strips);
            let reloaded: GameState =
                serde_json::from_slice(&serde_json::to_vec(&live).unwrap()).unwrap();
            for (mut state, restored) in [(live, false), (reloaded, true)] {
                let case = format!(
                    "{owner:?} tidebinder_first={tidebinder_first} strips={strips} \
                     restored={restored}"
                );
                pass_until(&mut state, |_, decision| {
                    matches!(decision, Decision::DeclareAttackers { .. })
                });
                let attack = Action::DeclareAttackers(vec![innocence]);
                crate::issue_v1::step(&mut state, attack).unwrap();
                pass_until_blocks(&mut state);
                let block = Action::DeclareBlockers(vec![(tidebinder, innocence)]);
                crate::issue_v1::step(&mut state, block).unwrap();
                pass_until(&mut state, |state, _| {
                    state.objects.get(innocence).zone != Zone::Battlefield
                });
                for dead in [innocence, tidebinder] {
                    assert_eq!(state.objects.get(dead).zone, Zone::Graveyard, "{case}");
                }
                let triggers = state.stack.iter().filter(|item| item.source == innocence);
                assert_eq!(triggers.count(), usize::from(!strips), "{case}");

                settled(&mut state);
                let expected = if strips {
                    Zone::Graveyard
                } else {
                    Zone::Battlefield
                };
                assert_eq!(state.objects.get(innocence).zone, expected, "{case}");
            }
        }
    }
}
